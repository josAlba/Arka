//! Restore drills (SDD §10.11) in the composition root: the SQLite store, the
//! pipeline over the real adapters (the explorer's converters, the restore registry, the
//! staging area, the read store of the destinations), the runtime (one drill at a time) and
//! the scheduler in the quiet hours.

use std::sync::Arc;
use std::time::Duration;

use arka_application::drill::DrillContext;
use arka_application::drill::pipeline::{DrillDeps, DrillPipeline};
use arka_application::drill::progress::DrillProgress;
use arka_application::drill::scheduler::{DrillScheduler, DrillSchedulerDeps};
use arka_application::dto::ReadModelInvalidatedEvent;
use arka_application::ports::{
    ArchiveReader, Clock, DestinationStore, DumpConverters, RestoreRegistry, SecretStore,
    ServerSlots, StagingArea, VersionIndexReader,
};
use arka_infrastructure::drill::{
    DRILL_TICK, Sha256FileDigester, SqliteDrillReader, SqliteDrillStore, TokioDrillRuntime,
};
use arka_infrastructure::persistence::Persistence;
use arka_infrastructure::system::TokioSleeper;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::events::{UiEmitter, UiEvent};

/// What the drills need from the other parts of the backend.
pub struct DrillInputs {
    pub destination: Arc<dyn DestinationStore>,
    pub staging: Arc<dyn StagingArea>,
    pub archives: Arc<dyn ArchiveReader>,
    pub index: Arc<dyn VersionIndexReader>,
    pub converters: Arc<DumpConverters>,
    pub restorers: Arc<RestoreRegistry>,
    pub secrets: Arc<dyn SecretStore>,
    pub slots: Arc<dyn ServerSlots>,
    pub clock: Arc<dyn Clock>,
    pub storage: Option<arka_application::storage::StorageContext>,
    pub emitter: Arc<dyn UiEmitter>,
    /// Reads deduplicated versions (ADR-013 §7).
    pub reader: Option<Arc<dyn arka_application::ports::VersionReader>>,
}

/// The drills of the backend.
pub struct DrillParts {
    pub ctx: DrillContext,
    runtime: TokioDrillRuntime,
    scheduler: Arc<DrillScheduler>,
    clock: Arc<dyn Clock>,
}

impl std::fmt::Debug for DrillParts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrillParts")
            .field("runtime", &self.runtime)
            .finish_non_exhaustive()
    }
}

/// Builds the store, the pipeline, the runtime and the scheduler.
#[must_use]
pub fn prepare(p: &Persistence, inputs: DrillInputs) -> DrillParts {
    let store = Arc::new(SqliteDrillStore::new(p.db.clone()));
    let progress = Arc::new(DrillProgress::new());
    {
        // "Probando restauración…" appears and goes away in the Registro.
        let emitter = inputs.emitter.clone();
        progress.set_observer(Arc::new(move || {
            emitter.emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
                keys: arka_application::drill::status_invalidated_keys(),
            }));
        }));
    }
    let pipeline = Arc::new(DrillPipeline::new(DrillDeps {
        versions: p.versions.clone(),
        plans: p.plans.clone(),
        servers: p.servers.clone(),
        runs: p.runs.clone(),
        destination: inputs.destination,
        staging: inputs.staging,
        archives: inputs.archives,
        index: inputs.index,
        converters: inputs.converters,
        restorers: inputs.restorers,
        secrets: inputs.secrets,
        slots: inputs.slots,
        digester: Arc::new(Sha256FileDigester),
        repository: store.clone(),
        journal: store.clone(),
        store: store.clone(),
        clock: inputs.clock.clone(),
        sleeper: Arc::new(TokioSleeper),
        progress: progress.clone(),
        storage: inputs.storage,
        busy_poll: Duration::from_secs(15),
        reader: inputs.reader,
    }));
    let runtime = TokioDrillRuntime::new(pipeline);
    let ctx = DrillContext {
        store: store.clone(),
        repository: store.clone(),
        reader: Arc::new(SqliteDrillReader::new(p.db.clone())),
        runner: Arc::new(runtime.clone()),
        progress: progress.clone(),
        activity: p.activity_log.clone(),
    };
    let scheduler = Arc::new(DrillScheduler::new(DrillSchedulerDeps {
        plans: p.plans.clone(),
        versions: p.versions.clone(),
        settings: p.settings.clone(),
        store: store.clone(),
        repository: store,
        progress,
        runner: Arc::new(runtime.clone()),
        clock: inputs.clock.clone(),
    }));
    DrillParts {
        ctx,
        runtime,
        scheduler,
        clock: inputs.clock,
    }
}

impl DrillParts {
    /// The start-up purge and the scheduler (every minute, in local time).
    #[must_use]
    pub fn start(&self, cancel: &CancellationToken) -> JoinHandle<()> {
        self.runtime.spawn_scheduler(
            self.scheduler.clone(),
            Arc::new(|t: chrono::DateTime<chrono::Utc>| {
                t.with_timezone(&chrono::Local).naive_local()
            }),
            self.clock.clone(),
            DRILL_TICK,
            cancel.clone(),
        )
    }

    /// Cancels the drills and waits for them to clean up.
    pub async fn shutdown(&self, grace: Duration) {
        self.runtime.shutdown(grace).await;
    }
}
