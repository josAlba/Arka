//! The space watch in the composition root (SDD §10.9): its SQLite storage, the probes of
//! every family, the gauge of the restores and the periodic monitor. Called by `wiring.rs`.

use std::sync::Arc;

use arka_application::bus::CommandBus;
use arka_application::ports::{Clock, DestinationStore, SecretStore, ServerSlots};
use arka_application::space::ports::SpaceChecker;
use arka_application::space::{SpaceContext, SpaceMeasurer};
use arka_infrastructure::persistence::Persistence;
use arka_infrastructure::source_control::{SqliteCapabilityStore, default_commands};
use arka_infrastructure::space::{
    DbDataDirProbe, SpaceMonitor, SpaceMonitorConfig, SqliteSpaceRepository, default_probes,
};
use arka_infrastructure::system::TokioSleeper;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// What the buses and the restores need.
pub struct SpaceParts {
    pub ctx: SpaceContext,
    /// Measures where a restore writes (`RestoreContext.space`, `RestoreDeps.space`).
    pub measurer: Arc<SpaceMeasurer>,
}

/// Everything of the space watch over the database of `p`.
pub fn prepare(
    p: &Persistence,
    secrets: Arc<dyn SecretStore>,
    destination: Arc<dyn DestinationStore>,
    slots: Arc<dyn ServerSlots>,
    clock: Arc<dyn Clock>,
) -> SpaceParts {
    let repo = Arc::new(SqliteSpaceRepository::new(p.db.clone()));
    let ctx = SpaceContext {
        servers: p.servers.clone(),
        plans: p.plans.clone(),
        schematic: p.schematic.clone(),
        settings: p.settings.clone(),
        watches: repo.clone(),
        reader: repo,
        probes: default_probes(default_commands()),
        data_dirs: vec![Arc::new(DbDataDirProbe)],
        capabilities: Arc::new(SqliteCapabilityStore::new(p.db.clone())),
        secrets,
        destination,
        slots,
        sleeper: Arc::new(TokioSleeper),
        clock,
        storage: None,
    };
    SpaceParts {
        measurer: Arc::new(SpaceMeasurer::new(ctx.clone())),
        ctx,
    }
}

/// The periodic measures of the servers (every 30 minutes by default).
pub fn start(
    p: &Persistence,
    bus: Arc<CommandBus>,
    config: SpaceMonitorConfig,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    let checker: Arc<dyn SpaceChecker> = bus;
    Arc::new(SpaceMonitor::new(p.servers.clone(), checker, config)).spawn(cancel)
}
