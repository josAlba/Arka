//! Composition of the Containers context (ADR-010): repositories, read models, the global
//! pause and the [`ContainerMonitor`], with its telemetry to the UI
//! (`containers://metrics`, `containers://connection`). Called by `wiring.rs`.

use std::sync::{Arc, OnceLock};

use arka_application::bus::CommandBus;
use arka_application::containers::ContainersContext;
use arka_application::containers::dto::{ContainerConnectionEvent, ContainerMetricsEvent};
use arka_application::containers::logs::ContainerLogSessions;
use arka_application::containers::ports::{ContainerDetail, ContainerInspector};
use arka_application::ports::{
    Clock, ConnectorError, ConnectorErrorKind, ConnectorRegistry, RepoError, SecretStore,
    ServerRepository, ServerSlots,
};
use arka_domain::containers::ContainerId;
use arka_domain::shared::ServerId;
use arka_infrastructure::containers::{
    ContainerMonitor, ContainerTelemetry, DockerActuator, DockerProbe, MonitorConfig, MonitorDeps,
    SqliteContainerGroupRepository, SqliteContainerInventoryRepository, SqliteContainerMapReader,
    SqliteMetricsHistory, SqliteMonitoringSwitch,
};
use arka_infrastructure::persistence::Persistence;
use async_trait::async_trait;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::events::{UiEmitter, UiEvent};

/// Sends the telemetry of the monitor to the UI.
struct UiTelemetry(Arc<dyn UiEmitter>);

impl ContainerTelemetry for UiTelemetry {
    fn metrics(&self, event: ContainerMetricsEvent) {
        self.0.emit(UiEvent::ContainerMetrics(event));
    }

    fn connection(&self, event: ContainerConnectionEvent) {
        self.0.emit(UiEvent::ContainerConnection(event));
    }
}

/// The handlers need the monitor (side panel) and the monitor needs the command bus: the
/// monitor is plugged in once the bus exists.
#[derive(Default)]
struct DeferredInspector(OnceLock<Arc<ContainerMonitor>>);

#[async_trait]
impl ContainerInspector for DeferredInspector {
    async fn inspect(
        &self,
        server: ServerId,
        id: &ContainerId,
    ) -> Result<ContainerDetail, ConnectorError> {
        match self.0.get() {
            Some(monitor) => monitor.inspect(server, id).await,
            None => Err(ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "the container monitor is not running yet",
            )),
        }
    }
}

/// What the buses need, before the monitor starts.
pub struct ContainersParts {
    pub ctx: ContainersContext,
    switch: Arc<SqliteMonitoringSwitch>,
    inspector: Arc<DeferredInspector>,
    history: Arc<SqliteMetricsHistory>,
}

/// The running Containers context.
pub struct ContainersRuntime {
    pub monitor: Arc<ContainerMonitor>,
    /// The open log streams (closed when the app quits).
    pub logs: Arc<ContainerLogSessions>,
}

/// What the phase-3 handlers need besides the database (RF-32, RF-33).
pub struct ContainersInputs {
    pub clock: Arc<dyn Clock>,
    pub secrets: Arc<dyn SecretStore>,
    /// The slots of the executor: an action never overlaps a backup or a restore.
    pub slots: Arc<dyn ServerSlots>,
    pub connectors: Arc<ConnectorRegistry>,
}

/// Repositories, read models and the global pause over the database of `p`.
pub async fn prepare(
    p: &Persistence,
    inputs: ContainersInputs,
) -> Result<ContainersParts, RepoError> {
    let ContainersInputs {
        clock,
        secrets,
        slots,
        connectors,
    } = inputs;
    let db = p.db.clone();
    let history = Arc::new(SqliteMetricsHistory::new(db.clone()));
    let switch = Arc::new(SqliteMonitoringSwitch::load(db.clone()).await?);
    let inspector = Arc::new(DeferredInspector::default());
    let ctx = ContainersContext {
        servers: p.servers.clone(),
        inventories: Arc::new(SqliteContainerInventoryRepository::new(db.clone())),
        groups: Arc::new(SqliteContainerGroupRepository::new(db.clone())),
        map: Arc::new(SqliteContainerMapReader::new(db)),
        schematic: p.schematic.clone(),
        switch: switch.clone(),
        inspector: inspector.clone(),
        outbox: p.outbox.clone(),
        clock,
        actuator: Arc::new(DockerActuator::new()),
        slots,
        secrets,
        plans: p.plans.clone(),
        history: history.clone(),
        connectors,
        logs: Arc::new(ContainerLogSessions::new()),
    };
    Ok(ContainersParts {
        ctx,
        switch,
        inspector,
        history,
    })
}

impl ContainersParts {
    /// Starts the monitor (its own SSH connections; it never shares the semaphores of the
    /// runs). It stops with `cancel`.
    pub fn start(
        self,
        bus: Arc<CommandBus>,
        servers: Arc<dyn ServerRepository>,
        secrets: Arc<dyn SecretStore>,
        emitter: Arc<dyn UiEmitter>,
        config: MonitorConfig,
        cancel: CancellationToken,
    ) -> (ContainersRuntime, JoinHandle<()>) {
        let monitor = ContainerMonitor::new(
            MonitorDeps {
                servers,
                secrets,
                probe: Arc::new(DockerProbe::new()),
                observer: bus,
                telemetry: Arc::new(UiTelemetry(emitter)),
                paused: self.switch.subscribe(),
                history: Some(self.history),
                clock: self.ctx.clock.clone(),
            },
            config,
        );
        let _ = self.inspector.0.set(monitor.clone());
        let logs = self.ctx.logs.clone();
        let closing = logs.clone();
        let watch = cancel.clone();
        let task = monitor.spawn(cancel);
        // The log streams end with the app.
        tokio::spawn(async move {
            watch.cancelled().await;
            closing.close_all();
        });
        (ContainersRuntime { monitor, logs }, task)
    }
}
