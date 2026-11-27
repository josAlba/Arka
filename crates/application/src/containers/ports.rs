//! Ports of the Containers context (SDD §11.1 `ContainerProbe`, §13).

use std::sync::Arc;

use arka_domain::containers::{
    ContainerGroup, ContainerGroupId, ContainerGroupName, ContainerId, ContainerInventory,
    ContainerObservation, DockerReachability, InventorySnapshot, ObservedContainer,
    UnreachableReason,
};
use arka_domain::inventory::{HostKeyFingerprint, MonitoringMode};
use arka_domain::shared::ServerId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::dto::DockerViaDto;
use crate::dto::ActivityLevel;
use crate::error::AppError;
use crate::ports::{ConnectorError, RepoError, ResolvedAccess};

/// `ContainerInventory` (one per server). `save` follows the contract of every repository
/// (aggregate + events in the outbox in one transaction, optimistic version).
#[async_trait]
pub trait ContainerInventoryRepository: Send + Sync {
    async fn get(&self, server: ServerId) -> Result<Option<ContainerInventory>, RepoError>;
    async fn save(&self, inventory: &mut ContainerInventory) -> Result<(), RepoError>;
}

/// `ContainerGroup`. `delete` removes the row and stores its pending events.
#[async_trait]
pub trait ContainerGroupRepository: Send + Sync {
    async fn get(&self, id: ContainerGroupId) -> Result<Option<ContainerGroup>, RepoError>;
    /// Case-insensitive lookup by name.
    async fn find_by_name(
        &self,
        name: &ContainerGroupName,
    ) -> Result<Option<ContainerGroup>, RepoError>;
    /// Every group, by position.
    async fn list(&self) -> Result<Vec<ContainerGroup>, RepoError>;
    async fn save(&self, group: &mut ContainerGroup) -> Result<(), RepoError>;
    async fn delete(&self, group: &mut ContainerGroup) -> Result<(), RepoError>;
}

/// A server with a Docker access, as projected in `rm_container_servers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerServerRow {
    pub server_id: ServerId,
    pub monitoring: MonitoringMode,
    pub via: DockerViaDto,
    pub reachability: DockerReachability,
    pub observed_at: Option<DateTime<Utc>>,
}

/// One transition of a container (`rm_container_history`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerHistoryRow {
    pub ts: DateTime<Utc>,
    pub level: ActivityLevel,
    pub message: String,
}

/// Read models of the tab (`rm_container_servers`, `rm_container_map`,
/// `rm_container_history`).
#[async_trait]
pub trait ContainerMapReader: Send + Sync {
    /// Servers with a Docker access.
    async fn servers(&self) -> Result<Vec<ContainerServerRow>, RepoError>;
    /// Every known container, by server and name.
    async fn containers(&self) -> Result<Vec<(ServerId, ObservedContainer)>, RepoError>;
    /// The last transitions of a container (by name: it survives recreations), newest first.
    async fn history(
        &self,
        server: ServerId,
        name: &str,
        limit: u32,
    ) -> Result<Vec<ContainerHistoryRow>, RepoError>;
}

/// The global pause ("Pausar la monitorización de contenedores"). A setting, not domain:
/// the monitor follows it at once.
#[async_trait]
pub trait ContainerMonitoringSwitch: Send + Sync {
    fn paused(&self) -> bool;
    async fn set_paused(&self, paused: bool) -> Result<(), RepoError>;
}

/// Facts of the Docker engine (`GET /version` + `/info`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineInfo {
    pub version: String,
    pub api_version: String,
    pub cpus: u32,
    pub memory_bytes: u64,
    pub containers: u32,
    /// `api` (forwarded socket) or `cli` (`docker … --format json` over `exec`).
    pub transport: ProbeTransport,
}

/// How a session talks to the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeTransport {
    Api,
    Cli,
}

/// CPU of one stats sample.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CpuReading {
    /// Counters of the API: the percentage needs two samples.
    Counters {
        total: u64,
        system: u64,
        online_cpus: u32,
    },
    /// The CLI already computes it.
    Percent(f64),
}

/// One raw stats sample of a container (cumulative counters).
#[derive(Debug, Clone, PartialEq)]
pub struct RawContainerStats {
    pub read_at: DateTime<Utc>,
    pub cpu: CpuReading,
    /// `usage − inactive_file`.
    pub memory_used: u64,
    pub memory_limit: Option<u64>,
    pub net_rx: u64,
    pub net_tx: u64,
    pub block_read: u64,
    pub block_write: u64,
}

/// A mount of a container.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountInfo {
    pub kind: String,
    pub source: String,
    pub destination: String,
    pub read_only: bool,
}

/// The last healthcheck.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthcheckInfo {
    pub status: arka_domain::containers::ContainerHealth,
    pub failing_streak: u32,
    pub last_output: Option<String>,
    pub last_exit_code: Option<i64>,
    pub last_check_at: Option<DateTime<Utc>>,
}

/// What `inspect` tells beyond the list. **Never the environment variables**: the
/// adapters do not read them (they usually carry secrets).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContainerDetail {
    pub ports: Vec<String>,
    pub mounts: Vec<MountInfo>,
    pub networks: Vec<String>,
    pub labels: Vec<(String, String)>,
    pub healthcheck: Option<HealthcheckInfo>,
    pub restart_count: u32,
    pub command: Option<String>,
    pub created_at: Option<DateTime<Utc>>,
}

/// An open, read-only connection to one Docker engine. Calls may run concurrently (each
/// opens its own channel).
#[async_trait]
pub trait ContainerSession: Send + Sync {
    /// The SSH host key the server presented (`None` for this Mac).
    fn host_key(&self) -> Option<HostKeyFingerprint>;
    async fn engine(&self) -> Result<EngineInfo, ConnectorError>;
    /// Every container (`all=true`), as observations.
    async fn list(&self) -> Result<Vec<ContainerObservation>, ConnectorError>;
    async fn stats(&self, id: &ContainerId) -> Result<RawContainerStats, ConnectorError>;
    async fn inspect(&self, id: &ContainerId) -> Result<ContainerDetail, ConnectorError>;
    /// Closes the SSH connection (idempotent).
    async fn close(&self);
}

/// Reading of the container engine (read-only; ADR-010). Implemented over the API (socket
/// forwarded with `direct-streamlocal`) with the `docker` CLI over `exec` as fallback; both
/// pass the same contract battery. Over SSH, an unknown or changed host key is refused
/// (only the access test reports it, for TOFU).
#[async_trait]
pub trait ContainerProbe: Send + Sync {
    async fn open(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Arc<dyn ContainerSession>, ConnectorError>;
}

/// The side panel asks the monitor (it reuses its connection when one is open).
#[async_trait]
pub trait ContainerInspector: Send + Sync {
    async fn inspect(
        &self,
        server: ServerId,
        id: &ContainerId,
    ) -> Result<ContainerDetail, ConnectorError>;
}

/// What the monitor tells the domain (implemented by the command bus: it dispatches
/// `ObserveContainers` / `MarkDockerUnreachable`).
#[async_trait]
pub trait ContainerObserver: Send + Sync {
    async fn observe(&self, server: ServerId, snapshot: InventorySnapshot) -> Result<(), AppError>;
    async fn unreachable(
        &self,
        server: ServerId,
        reason: UnreachableReason,
    ) -> Result<(), AppError>;
}
