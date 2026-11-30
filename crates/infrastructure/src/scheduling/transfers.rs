//! [`TransferRunner`]: runs the transfers between destinations in the background (SDD
//! §6.11.2).
//!
//! - **Requests**: [`TransferHandle::submit`] (`TransferDestination`, "Reanudar") through a
//!   channel; [`TransferHandle::cancel`] cancels the token of a running one.
//! - **Concurrency**: one transfer per destination at a time, with the locks of the copy
//!   synchronizer ([`DestinationLocks`]): a transfer waits for both destinations and holds
//!   them until it ends, so it never coincides with a delivery of pending copies to them.
//!   The power assertion is held while it runs.
//! - **Recovery**: at start, the queued transfers run again and the ones that were running
//!   when Arka closed are paused (`Failed { resumable }`): "Reanudar" continues them.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use arka_application::ports::{Clock, PowerGuard};
use arka_application::storage::DestinationTransferService;
use arka_application::storage::ports::{TransferRepository, TransferRuntime};
use arka_domain::shared::TransferId;
use arka_domain::storage::TransferState;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

use super::copy_sync::DestinationLocks;

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

type Tokens = Arc<Mutex<HashMap<TransferId, CancellationToken>>>;

/// The [`TransferRuntime`] the handlers use (created before the runner, so the
/// `StorageContext` can hold it).
#[derive(Debug, Clone)]
pub struct TransferHandle {
    tx: mpsc::UnboundedSender<TransferId>,
    tokens: Tokens,
}

impl TransferHandle {
    /// The handle and the receiver the [`TransferRunner`] consumes.
    #[must_use]
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<TransferId>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (
            Self {
                tx,
                tokens: Arc::new(Mutex::new(HashMap::new())),
            },
            rx,
        )
    }
}

impl TransferRuntime for TransferHandle {
    fn submit(&self, id: TransferId) {
        if self.tx.send(id).is_err() {
            tracing::debug!(transfer_id = %id, "transfer runner not running: request dropped");
        }
    }

    fn cancel(&self, id: TransferId) -> bool {
        match lock(&self.tokens).get(&id) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }
}

/// See the module docs.
pub struct TransferRunner {
    service: Arc<DestinationTransferService>,
    transfers: Arc<dyn TransferRepository>,
    locks: Arc<DestinationLocks>,
    power: Arc<dyn PowerGuard>,
    clock: Arc<dyn Clock>,
    tokens: Tokens,
}

impl TransferRunner {
    #[must_use]
    pub fn new(
        service: Arc<DestinationTransferService>,
        transfers: Arc<dyn TransferRepository>,
        locks: Arc<DestinationLocks>,
        power: Arc<dyn PowerGuard>,
        clock: Arc<dyn Clock>,
        handle: &TransferHandle,
    ) -> Self {
        Self {
            service,
            transfers,
            locks,
            power,
            clock,
            tokens: handle.tokens.clone(),
        }
    }

    /// Runs until `shutdown`: the recovered transfers, then the requests of the handle.
    pub async fn run(
        self: Arc<Self>,
        mut requests: mpsc::UnboundedReceiver<TransferId>,
        shutdown: CancellationToken,
    ) {
        let mut tasks = JoinSet::new();
        for id in self.recover().await {
            self.spawn(&mut tasks, id, &shutdown);
        }
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                request = requests.recv() => {
                    let Some(id) = request else { break };
                    self.spawn(&mut tasks, id, &shutdown);
                }
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
        shutdown.cancel();
        while tasks.join_next().await.is_some() {}
    }

    /// The queued transfers to run again; the running ones (Arka closed meanwhile) paused.
    async fn recover(&self) -> Vec<TransferId> {
        let active = match self.transfers.active().await {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!(error = %e, "transfers not recovered");
                return Vec::new();
            }
        };
        let mut queued = Vec::new();
        for mut t in active {
            if *t.state() == TransferState::Queued {
                queued.push(t.id());
                continue;
            }
            let to = t.to();
            if let Err(e) = t.fail(
                to,
                true,
                "Arka se cerró durante la transferencia",
                self.clock.now(),
            ) {
                tracing::warn!(transfer_id = %t.id(), error = %e, "transfer not paused");
                continue;
            }
            if let Err(e) = self.transfers.save(&mut t).await {
                tracing::warn!(transfer_id = %t.id(), error = %e, "transfer not paused");
            }
        }
        queued
    }

    fn spawn(
        self: &Arc<Self>,
        tasks: &mut JoinSet<()>,
        id: TransferId,
        shutdown: &CancellationToken,
    ) {
        let cancel = shutdown.child_token();
        {
            let mut tokens = lock(&self.tokens);
            if tokens.contains_key(&id) {
                return; // Already running.
            }
            tokens.insert(id, cancel.clone());
        }
        let (me, shutdown) = (self.clone(), shutdown.clone());
        tasks.spawn(async move {
            me.execute(id, &cancel, &shutdown).await;
            lock(&me.tokens).remove(&id);
        });
    }

    async fn execute(
        &self,
        id: TransferId,
        cancel: &CancellationToken,
        shutdown: &CancellationToken,
    ) {
        let transfer = match self.transfers.get(id).await {
            Ok(Some(t)) => t,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(transfer_id = %id, error = %e, "transfer not read");
                return;
            }
        };
        let sides = [transfer.from(), transfer.to()];
        let Some(lease) = self.locks.lease(&sides, cancel).await else {
            // Cancelled while waiting for its destinations.
            if !shutdown.is_cancelled()
                && let Err(e) = self.service.run(id, cancel, shutdown).await
            {
                tracing::warn!(transfer_id = %id, error = %e, "transfer not cancelled");
            }
            return;
        };
        let _power = self.power.hold("Arka: transfiriendo copias entre destinos");
        if let Err(e) = self.service.run(id, cancel, shutdown).await {
            tracing::error!(transfer_id = %id, error = %e, "transfer failed internally");
        }
        drop(lease);
    }
}
