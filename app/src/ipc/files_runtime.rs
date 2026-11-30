//! Composition of the server file explorer (SDD §14.12): `RemoteFs` for SFTP, FTP/FTPS and
//! this computer, the transfer queue (its own semaphore of 2 per server and the power
//! assertion), the `files://transfers` sampler and the cancellation at shutdown.

use std::sync::Arc;
use std::time::Duration;

use arka_application::files::FilesContext;
use arka_application::files::ports::TransferQueue;
use arka_application::ports::{
    ArchiveReader, Clock, DestinationStore, PowerGuard, SecretStore, VersionIndexReader,
};
use arka_infrastructure::connectors::limited_remote_fs;
use arka_infrastructure::files::{
    LocalTreeInspector, QueueConfig, Sha256Hasher, TokioTransferQueue,
};
use arka_infrastructure::persistence::Persistence;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::events::{UiEmitter, UiEvent};

/// `files://transfers` at most this often.
pub const TRANSFERS_INTERVAL: Duration = Duration::from_millis(200);

/// What the backend keeps of the file explorer.
#[derive(Clone)]
pub struct FilesParts {
    pub ctx: FilesContext,
    queue: TokioTransferQueue,
}

impl std::fmt::Debug for FilesParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilesParts")
            .field("queue", &self.queue)
            .finish_non_exhaustive()
    }
}

/// The ports the explorer needs from the rest of the backend.
pub struct FilesInputs {
    pub secrets: Arc<dyn SecretStore>,
    pub clock: Arc<dyn Clock>,
    pub power: Arc<dyn PowerGuard>,
    pub destination: Arc<dyn DestinationStore>,
    pub archives: Arc<dyn ArchiveReader>,
    pub index: Arc<dyn VersionIndexReader>,
    /// The bandwidth limits of the servers (SDD §10.17).
    pub governor: Arc<dyn arka_application::ports::BandwidthGovernor>,
}

#[must_use]
pub fn prepare(p: &Persistence, inputs: FilesInputs) -> FilesParts {
    let fs = Arc::new(limited_remote_fs(Some(inputs.governor.clone())));
    let queue = TokioTransferQueue::new(
        fs.clone(),
        p.activity_log.clone(),
        inputs.clock.clone(),
        inputs.power,
        QueueConfig::default(),
    );
    let transfers: Arc<dyn TransferQueue> = Arc::new(queue.clone());
    FilesParts {
        ctx: FilesContext {
            servers: p.servers.clone(),
            plans: p.plans.clone(),
            secrets: inputs.secrets,
            fs,
            transfers,
            local: Arc::new(LocalTreeInspector),
            hasher: Arc::new(Sha256Hasher),
            activity: p.activity_log.clone(),
            catalog: p.catalog.clone(),
            versions: p.versions.clone(),
            index: inputs.index,
            archives: inputs.archives,
            destination: inputs.destination,
            clock: inputs.clock,
        },
        queue,
    }
}

impl FilesParts {
    /// `files://transfers`: the whole queue whenever it changes (≤ 5 Hz).
    pub fn spawn_sampler(
        &self,
        emitter: Arc<dyn UiEmitter>,
        cancel: CancellationToken,
    ) -> JoinHandle<()> {
        let queue = self.queue.clone();
        let mut changes = queue.changes();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    changed = changes.changed() => if changed.is_err() { break },
                }
                // Coalesce a burst of progress updates into one event.
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    () = tokio::time::sleep(TRANSFERS_INTERVAL) => {}
                }
                changes.mark_unchanged();
                emitter.emit(UiEvent::FileTransfers(queue.list()));
            }
        })
    }

    /// Shutdown: cancels every transfer (a file being written is discarded).
    pub fn shutdown(&self) {
        self.queue.cancel_all();
    }
}
