//! Composition of the data explorer (SDD §14.13): the converters, the read-only sandbox, the
//! workspace (`staging/explore`), the pipeline and its runtime (one conversion at a time),
//! the `explorer://progress` sampler and the clean-up at start-up and shutdown.

use std::sync::Arc;
use std::time::Duration;

use arka_application::explorer::{
    ExplorerContext, ExplorerDeps, ExplorerLimits, ExplorerPipeline, ExplorerSessions,
};
use arka_application::ports::{
    ArchiveReader, DestinationStore, ExplorerWorkspace, StagingArea, VersionRepository,
};
use arka_infrastructure::explorer::{
    LocalExplorerWorkspace, SqliteSandbox, TokioExplorerRuntime, default_converters,
};
use arka_infrastructure::repository::LocalStorage;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

use crate::events::{UiEmitter, UiEvent};

/// How often the conversions are sampled (≤ 10 Hz).
pub const EXPLORER_PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// The explorer pieces the backend keeps.
#[derive(Clone)]
pub struct ExplorerParts {
    pub ctx: ExplorerContext,
    runtime: TokioExplorerRuntime,
    workspace: Arc<LocalExplorerWorkspace>,
}

impl std::fmt::Debug for ExplorerParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExplorerParts")
            .field("runtime", &self.runtime)
            .finish_non_exhaustive()
    }
}

/// The ports the explorer needs from the rest of the backend.
pub struct ExplorerInputs {
    pub storage: Arc<LocalStorage>,
    pub versions: Arc<dyn VersionRepository>,
    pub destination: Arc<dyn DestinationStore>,
    pub staging: Arc<dyn StagingArea>,
    pub archives: Arc<dyn ArchiveReader>,
}

/// Builds the explorer and deletes what a previous process left in `staging/explore`.
pub async fn prepare(inputs: ExplorerInputs) -> ExplorerParts {
    let workspace = Arc::new(LocalExplorerWorkspace::new(inputs.storage));
    match workspace.purge().await {
        Ok(0) => {}
        Ok(n) => tracing::info!(files = n, "leftover explorer databases deleted"),
        Err(e) => tracing::warn!(error = %e, "explorer workspace not purged"),
    }
    let sessions = Arc::new(ExplorerSessions::new());
    let converters = Arc::new(default_converters());
    let pipeline = Arc::new(ExplorerPipeline::new(ExplorerDeps {
        sessions: sessions.clone(),
        converters: converters.clone(),
        workspace: workspace.clone(),
        versions: inputs.versions,
        destination: inputs.destination,
        staging: inputs.staging,
        archives: inputs.archives,
    }));
    let runtime = TokioExplorerRuntime::new(pipeline);
    ExplorerParts {
        ctx: ExplorerContext {
            sessions,
            runtime: Arc::new(runtime.clone()),
            sandbox: Arc::new(SqliteSandbox::new()),
            workspace: workspace.clone(),
            converters,
            limits: ExplorerLimits::default(),
        },
        runtime,
        workspace,
    }
}

impl ExplorerParts {
    /// `explorer://progress`: the explorers whose conversion changed, every 100 ms.
    pub fn spawn_sampler(
        &self,
        emitter: Arc<dyn UiEmitter>,
        cancel: CancellationToken,
    ) -> JoinHandle<()> {
        let sessions = self.ctx.sessions.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(EXPLORER_PROGRESS_INTERVAL);
            ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    _ = ticker.tick() => {}
                }
                let changed = sessions.changed();
                if !changed.is_empty() {
                    emitter.emit(UiEvent::ExplorerProgress(changed));
                }
            }
        })
    }

    /// Shutdown: cancels the conversions, forgets the explorers and deletes their databases.
    pub async fn shutdown(&self) {
        self.runtime.cancel_all();
        for id in self.ctx.sessions.ids() {
            self.ctx.sessions.forget(&id);
        }
        // Give a running conversion a moment to notice and close its file.
        for _ in 0..50 {
            if self.runtime.active().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        if let Err(e) = self.workspace.purge().await {
            tracing::warn!(error = %e, "explorer workspace not purged at shutdown");
        }
    }
}
