//! Everything the container handlers need, assembled by the composition root.

use std::sync::Arc;

use super::ports::{
    ContainerGroupRepository, ContainerInspector, ContainerInventoryRepository, ContainerMapReader,
    ContainerMonitoringSwitch,
};
use crate::ports::{Clock, OutboxWriter, SchematicReader, ServerRepository};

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
}
