//! Everything the container handlers need, assembled by the composition root.

use std::sync::Arc;

use super::logs::ContainerLogSessions;
use super::ports::{
    ContainerActuator, ContainerGroupRepository, ContainerInspector, ContainerInventoryRepository,
    ContainerMapReader, ContainerMonitoringSwitch, MetricsHistoryReader,
};
use crate::ports::{
    Clock, ConnectorRegistry, OutboxWriter, PlanRepository, SchematicReader, SecretStore,
    ServerRepository, ServerSlots,
};

/// The ports of the Containers context. Each handler keeps only the ones it uses.
#[derive(Clone)]
pub struct ContainersContext {
    pub servers: Arc<dyn ServerRepository>,
    pub inventories: Arc<dyn ContainerInventoryRepository>,
    pub groups: Arc<dyn ContainerGroupRepository>,
    /// `rm_container_*`.
    pub map: Arc<dyn ContainerMapReader>,
    /// `rm_servers` (names, health and identity of the servers).
    pub schematic: Arc<dyn SchematicReader>,
    /// The global pause.
    pub switch: Arc<dyn ContainerMonitoringSwitch>,
    /// Live detail of a container (the monitor).
    pub inspector: Arc<dyn ContainerInspector>,
    /// Events of the whole list of groups (reorder).
    pub outbox: Arc<dyn OutboxWriter>,
    pub clock: Arc<dyn Clock>,
    // --- Phase 3 (RF-32, RF-33) ------------------------------------------------------------
    /// The actions of the user (its own port and allowlist, never the monitor's).
    pub actuator: Arc<dyn ContainerActuator>,
    /// The per-server slots of the executor: an action never overlaps a backup or a restore
    /// of the same server.
    pub slots: Arc<dyn ServerSlots>,
    pub secrets: Arc<dyn SecretStore>,
    /// The backup tasks of a container (the warning before stopping it).
    pub plans: Arc<dyn PlanRepository>,
    /// The aggregated metrics history.
    pub history: Arc<dyn MetricsHistoryReader>,
    /// The dumper of database containers (`ListContainerDatabases`).
    pub connectors: Arc<ConnectorRegistry>,
    /// The open log streams.
    pub logs: Arc<ContainerLogSessions>,
}
