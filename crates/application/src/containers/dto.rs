//! Contract of the Containers tab (SDD §14.8, §15): what the queries return, what the UI
//! sends and the payloads of `containers://metrics` and `containers://connection`.

use arka_domain::DomainError;
use arka_domain::containers::{
    ComposeProject, ComposeService, ContainerHealth, ContainerName, ContainerState,
    ContainerStatus, MembershipReason, MembershipSelector, NamePattern, UnreachableKind,
};
use arka_domain::inventory::MonitoringMode;
use arka_domain::shared::ServerId;

use crate::dto::{IconRefDto, IdentityColorDto, IdentityDto};
use crate::support::parse_id;

macro_rules! ipc_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub enum $name { $($variant),+ }
    };
}

ipc_enum!(
    /// `'off' | 'onDemand' | 'always'` (SDD §10.5).
    MonitoringModeDto {
        Off,
        OnDemand,
        Always
    }
);

impl From<MonitoringMode> for MonitoringModeDto {
    fn from(m: MonitoringMode) -> Self {
        match m {
            MonitoringMode::Off => Self::Off,
            MonitoringMode::OnDemand => Self::OnDemand,
            MonitoringMode::Always => Self::Always,
        }
    }
}

impl From<MonitoringModeDto> for MonitoringMode {
    fn from(m: MonitoringModeDto) -> Self {
        match m {
            MonitoringModeDto::Off => Self::Off,
            MonitoringModeDto::OnDemand => Self::OnDemand,
            MonitoringModeDto::Always => Self::Always,
        }
    }
}

ipc_enum!(
    /// How the Docker access travels: its own SSH login, the SFTP one, or this Mac.
    DockerViaDto { Ssh, Sftp, Local }
);

/// The Docker access of a server as stored (`GetServer`), without secrets.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DockerDetailDto {
    pub via: DockerViaDto,
    pub socket: String,
    pub monitoring: MonitoringModeDto,
}

ipc_enum!(
    /// `'created' | 'running' | 'paused' | 'restarting' | 'exited' | 'dead'`.
    ContainerStateDto {
        Created,
        Running,
        Paused,
        Restarting,
        Exited,
        Dead
    }
);

impl From<ContainerState> for ContainerStateDto {
    fn from(s: ContainerState) -> Self {
        match s {
            ContainerState::Created => Self::Created,
            ContainerState::Running => Self::Running,
            ContainerState::Paused => Self::Paused,
            ContainerState::Restarting => Self::Restarting,
            ContainerState::Exited { .. } => Self::Exited,
            ContainerState::Dead => Self::Dead,
        }
    }
}

ipc_enum!(
    /// `'none' | 'starting' | 'healthy' | 'unhealthy'`.
    ContainerHealthDto {
        None,
        Starting,
        Healthy,
        Unhealthy
    }
);

impl From<ContainerHealth> for ContainerHealthDto {
    fn from(h: ContainerHealth) -> Self {
        match h {
            ContainerHealth::None => Self::None,
            ContainerHealth::Starting => Self::Starting,
            ContainerHealth::Healthy => Self::Healthy,
            ContainerHealth::Unhealthy => Self::Unhealthy,
        }
    }
}

ipc_enum!(
    /// What the tab draws (SDD §14.8 "Estados de un contenedor"), computed by the backend.
    ContainerStatusDto {
        Running,
        Starting,
        Degraded,
        Failed,
        Stopped,
        Paused,
        NoData
    }
);

impl From<ContainerStatus> for ContainerStatusDto {
    fn from(s: ContainerStatus) -> Self {
        match s {
            ContainerStatus::Running => Self::Running,
            ContainerStatus::Starting => Self::Starting,
            ContainerStatus::Degraded => Self::Degraded,
            ContainerStatus::Failed => Self::Failed,
            ContainerStatus::Stopped => Self::Stopped,
            ContainerStatus::Paused => Self::Paused,
            ContainerStatus::NoData => Self::NoData,
        }
    }
}

ipc_enum!(
    /// Why Docker does not answer.
    UnreachableKindDto {
        Credentials,
        HostKey,
        SocketPermission,
        DockerStopped,
        ForwardingForbidden,
        Network,
        Api,
    }
);

impl From<UnreachableKind> for UnreachableKindDto {
    fn from(k: UnreachableKind) -> Self {
        match k {
            UnreachableKind::Credentials => Self::Credentials,
            UnreachableKind::HostKey => Self::HostKey,
            UnreachableKind::SocketPermission => Self::SocketPermission,
            UnreachableKind::DockerStopped => Self::DockerStopped,
            UnreachableKind::ForwardingForbidden => Self::ForwardingForbidden,
            UnreachableKind::Network => Self::Network,
            UnreachableKind::Api => Self::Api,
        }
    }
}

impl From<UnreachableKindDto> for UnreachableKind {
    fn from(k: UnreachableKindDto) -> Self {
        match k {
            UnreachableKindDto::Credentials => Self::Credentials,
            UnreachableKindDto::HostKey => Self::HostKey,
            UnreachableKindDto::SocketPermission => Self::SocketPermission,
            UnreachableKindDto::DockerStopped => Self::DockerStopped,
            UnreachableKindDto::ForwardingForbidden => Self::ForwardingForbidden,
            UnreachableKindDto::Network => Self::Network,
            UnreachableKindDto::Api => Self::Api,
        }
    }
}

ipc_enum!(
    /// `'unknown' | 'reachable' | 'unreachable'`.
    ReachabilityDto {
        Unknown,
        Reachable,
        Unreachable
    }
);

ipc_enum!(
    /// Why a container is in its group: dragged there (`exact`) or by a pattern.
    MembershipReasonDto { Exact, Pattern }
);

impl From<MembershipReason> for MembershipReasonDto {
    fn from(r: MembershipReason) -> Self {
        match r {
            MembershipReason::Exact => Self::Exact,
            MembershipReason::Pattern => Self::Pattern,
        }
    }
}

/// A server of the Containers tab: its Docker access and the last known inventory.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerServerDto {
    pub id: String,
    pub name: String,
    pub host: String,
    /// Health of the server (an `offline` server shows "sin datos").
    pub health: crate::dto::Health,
    pub identity: IdentityDto,
    pub monitoring: MonitoringModeDto,
    pub via: DockerViaDto,
    pub reachability: ReachabilityDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub engine_version: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub unreachable_reason: Option<UnreachableKindDto>,
    /// Technical detail of the last error (never a secret).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub unreachable_detail: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub unreachable_since: Option<String>,
    /// Last observation saved ("último inventario: hace 3 d").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub observed_at: Option<String>,
    pub container_count: u32,
    pub running_count: u32,
    /// Most relevant status of its containers (folded line).
    pub status: ContainerStatusDto,
    /// Problems (degraded or failed) among its containers, for the schematic badge.
    pub problem_count: u32,
    /// Its containers carry live data (monitoring active, not paused, Docker reachable).
    pub live: bool,
}

/// A container of the Containers tab (last known state; metrics arrive as telemetry).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerDto {
    pub server_id: String,
    pub id: String,
    pub name: String,
    pub image: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub project: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub service: Option<String>,
    pub state: ContainerStateDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub exit_code: Option<i32>,
    pub oom_killed: bool,
    pub health: ContainerHealthDto,
    /// What to draw. `noData` when the server has no live data.
    pub status: ContainerStatusDto,
    /// Restarts within the last 10 minutes.
    pub restarts: u32,
    pub restart_loop: bool,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub started_at: Option<String>,
    /// `8080→80/tcp`.
    pub ports: Vec<String>,
    /// When its state or health last changed.
    pub changed_at: String,
    /// Its group (`None` = "Sin grupo").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub group_id: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub membership: Option<MembershipReasonDto>,
}

/// A rule of a group (also what the UI sends). Never a Docker id.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum SelectorDto {
    Container {
        server_id: String,
        name: String,
    },
    ComposeService {
        server_id: String,
        project: String,
        service: String,
    },
    ComposeProject {
        server_id: String,
        project: String,
    },
    Pattern {
        #[cfg_attr(feature = "ipc", serde(default))]
        server_id: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default))]
        name: Option<String>,
        #[cfg_attr(feature = "ipc", serde(default))]
        image: Option<String>,
    },
}

impl From<&MembershipSelector> for SelectorDto {
    fn from(s: &MembershipSelector) -> Self {
        match s {
            MembershipSelector::Container { server, name } => Self::Container {
                server_id: server.to_string(),
                name: name.to_string(),
            },
            MembershipSelector::ComposeService {
                server,
                project,
                service,
            } => Self::ComposeService {
                server_id: server.to_string(),
                project: project.to_string(),
                service: service.to_string(),
            },
            MembershipSelector::ComposeProject { server, project } => Self::ComposeProject {
                server_id: server.to_string(),
                project: project.to_string(),
            },
            MembershipSelector::Pattern {
                server,
                name,
                image,
            } => Self::Pattern {
                server_id: server.map(|s| s.to_string()),
                name: name.as_ref().map(ToString::to_string),
                image: image.as_ref().map(ToString::to_string),
            },
        }
    }
}

impl TryFrom<&SelectorDto> for MembershipSelector {
    type Error = crate::AppError;

    fn try_from(s: &SelectorDto) -> Result<Self, Self::Error> {
        let server = |raw: &str| parse_id::<ServerId>(raw);
        let pattern = |raw: &Option<String>| -> Result<Option<NamePattern>, DomainError> {
            raw.as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(NamePattern::new)
                .transpose()
        };
        Ok(match s {
            SelectorDto::Container { server_id, name } => Self::Container {
                server: server(server_id)?,
                name: ContainerName::new(name)?,
            },
            SelectorDto::ComposeService {
                server_id,
                project,
                service,
            } => Self::ComposeService {
                server: server(server_id)?,
                project: ComposeProject::new(project)?,
                service: ComposeService::new(service)?,
            },
            SelectorDto::ComposeProject { server_id, project } => Self::ComposeProject {
                server: server(server_id)?,
                project: ComposeProject::new(project)?,
            },
            SelectorDto::Pattern {
                server_id,
                name,
                image,
            } => Self::pattern(
                server_id.as_deref().map(server).transpose()?,
                pattern(name)?,
                pattern(image)?,
            )?,
        })
    }
}

/// A user group of containers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerGroupDto {
    pub id: String,
    pub name: String,
    pub color: IdentityColorDto,
    /// OKLCH hue to paint with.
    pub hue: u16,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub icon: Option<IconRefDto>,
    pub position: u32,
    pub selectors: Vec<SelectorDto>,
    /// Index of the rules that match no container now ("sin coincidencias").
    pub unmatched_selectors: Vec<u32>,
    pub container_count: u32,
    pub running_count: u32,
    pub status: ContainerStatusDto,
}

/// `GetContainerMap`: everything the tab draws.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerMapDto {
    /// The global pause ("Pausar la monitorización de contenedores").
    pub paused: bool,
    pub servers: Vec<ContainerServerDto>,
    pub groups: Vec<ContainerGroupDto>,
    pub containers: Vec<ContainerDto>,
}

/// A container named by its stable facts (what the UI drags).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum ContainerTargetDto {
    /// One container (its service if it belongs to a compose project).
    Container { server_id: String, name: String },
    /// A whole compose project.
    Project { server_id: String, project: String },
}

/// A container in a preview.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerRefDto {
    pub server_id: String,
    pub server_name: String,
    pub name: String,
    pub image: String,
    /// Its group now (`None` = "Sin grupo").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub group_id: Option<String>,
}

/// `PreviewGroupMembership`: what the rules would change.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MembershipPreviewDto {
    /// Would be in the group (already there or entering).
    pub members: Vec<ContainerRefDto>,
    /// Would enter, taken from another group (or from "Sin grupo").
    pub entering: Vec<ContainerRefDto>,
    /// Are in the group now and would leave it.
    pub leaving: Vec<ContainerRefDto>,
    /// Match a rule but an earlier group keeps them.
    pub shadowed: Vec<ContainerRefDto>,
    /// Index of the rules that match nothing.
    pub unmatched_selectors: Vec<u32>,
}

/// A pattern of an earlier group that keeps a moved container ("La regla *db-** de *Bases
/// de datos* tiene prioridad").
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ShadowDto {
    pub group_id: String,
    pub group_name: String,
    /// The pattern, as text (`db-*`, `image *postgres*`).
    pub pattern: String,
}

/// Result of `MoveContainerToGroup`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MoveOutcomeDto {
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub shadowed_by: Option<ShadowDto>,
}

/// A mount of a container (no file contents).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MountDto {
    /// `bind`, `volume`, `tmpfs`.
    pub kind: String,
    pub source: String,
    pub destination: String,
    pub read_only: bool,
}

/// A label of a container.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct LabelDto {
    pub key: String,
    pub value: String,
}

/// Last healthcheck of a container.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct HealthcheckDto {
    pub status: ContainerHealthDto,
    pub failing_streak: u32,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub last_output: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub last_exit_code: Option<i64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub last_check_at: Option<String>,
}

/// What only the engine knows (inspect, **without environment variables**).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct LiveDetailDto {
    pub ports: Vec<String>,
    pub mounts: Vec<MountDto>,
    pub networks: Vec<String>,
    pub labels: Vec<LabelDto>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub healthcheck: Option<HealthcheckDto>,
    pub restart_count: u32,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub command: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub created_at: Option<String>,
}

/// One transition in the history of a container (from its activity).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerTransitionDto {
    pub ts: String,
    pub level: crate::dto::ActivityLevel,
    pub message: String,
}

/// `GetContainerDetail`: the side panel.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerDetailDto {
    pub container: ContainerDto,
    /// `None` with monitoring off or paused (no connection is opened) or when the engine
    /// did not answer (`liveError`).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub live: Option<LiveDetailDto>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub live_error: Option<String>,
    pub history: Vec<ContainerTransitionDto>,
    /// Backup tasks of databases of this container (stopping it warns).
    pub backup_plans: Vec<ContainerBackupPlanRefDto>,
    /// Engine guessed from the image ("Crear tarea de copia").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub db_engine: Option<ContainerDbEngineDto>,
    /// Monitoring on and not paused: the actions are possible.
    pub actions_available: bool,
}

// --- Telemetry (not domain: SDD §10.5) ----------------------------------------------------

// The rates are always finite (the monitor never produces NaN), so equality is total and
// the UI events can stay `Eq`.
impl Eq for ContainerMetricsDto {}
impl Eq for ContainerMetricsEvent {}
impl Eq for MetricsSeriesDto {}

/// Metrics of one container at one instant (rates already computed).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerMetricsDto {
    pub id: String,
    /// 0..=100 × CPUs of the host.
    pub cpu_percent: f64,
    pub memory_bytes: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub memory_limit_bytes: Option<u64>,
    pub net_rx_bps: f64,
    pub net_tx_bps: f64,
    pub block_read_bps: f64,
    pub block_write_bps: f64,
}

/// `containers://metrics`: one event per server, ≤ 1 every 2 s.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerMetricsEvent {
    pub server_id: String,
    pub sampled_at: String,
    pub containers: Vec<ContainerMetricsDto>,
}

ipc_enum!(
    /// `off | connecting | live | idle | unreachable` (SDD §15).
    ConnectionStatusDto {
        Off,
        Connecting,
        Live,
        Idle,
        Unreachable
    }
);

/// `containers://connection`: on every change.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerConnectionEvent {
    pub server_id: String,
    pub status: ConnectionStatusDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub reason: Option<UnreachableKindDto>,
    /// Sampling interval while connected (2000 watched, 60000 in the background).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub interval_ms: Option<u32>,
    /// Facts of the engine while connected (the server panel).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub engine: Option<EngineSummaryDto>,
}

/// Docker version, CPUs and memory of the host, and the transport in use.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct EngineSummaryDto {
    pub version: String,
    pub cpus: u32,
    pub memory_bytes: u64,
    /// `true`: the `docker` CLI over `exec` (the server does not forward sockets).
    pub via_cli: bool,
}

/// The last 10 minutes of one container (side panel sparklines).
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MetricsSeriesDto {
    pub id: String,
    pub sampled_at: Vec<String>,
    pub samples: Vec<ContainerMetricsDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selectors_roundtrip_and_validate() {
        let server = ServerId::new();
        let dto = SelectorDto::Pattern {
            server_id: Some(server.to_string()),
            name: Some("db-*".into()),
            image: Some("  ".into()),
        };
        let selector = MembershipSelector::try_from(&dto).unwrap();
        assert_eq!(
            SelectorDto::from(&selector),
            SelectorDto::Pattern {
                server_id: Some(server.to_string()),
                name: Some("db-*".into()),
                image: None,
            }
        );
        let empty = SelectorDto::Pattern {
            server_id: None,
            name: None,
            image: None,
        };
        assert!(MembershipSelector::try_from(&empty).is_err());
        let bad = SelectorDto::Container {
            server_id: "x".into(),
            name: "db".into(),
        };
        assert!(MembershipSelector::try_from(&bad).is_err());
    }

    #[test]
    fn modes_map_both_ways() {
        for mode in MonitoringMode::ALL {
            assert_eq!(MonitoringMode::from(MonitoringModeDto::from(mode)), mode);
        }
    }
}

// --- Phase 3: actions, logs, metrics history and database containers (RF-32, RF-33) ------

ipc_enum!(
    /// `'start' | 'stop' | 'restart'`.
    ContainerActionDto {
        Start,
        Stop,
        Restart
    }
);

impl From<ContainerActionDto> for arka_domain::containers::ContainerAction {
    fn from(a: ContainerActionDto) -> Self {
        match a {
            ContainerActionDto::Start => Self::Start,
            ContainerActionDto::Stop => Self::Stop,
            ContainerActionDto::Restart => Self::Restart,
        }
    }
}

ipc_enum!(
    /// `'done' | 'alreadyInState'`.
    ActionOutcomeDto {
        Done,
        AlreadyInState
    }
);

/// `RunContainerAction`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerActionResultDto {
    pub outcome: ActionOutcomeDto,
}

/// A backup task of a database of the container.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerBackupPlanRefDto {
    pub plan_id: String,
    pub name: String,
    pub database: String,
}

ipc_enum!(
    /// `'mysql' | 'postgres'` (MariaDB is `mysql`).
    ContainerDbEngineDto { Mysql, Postgres }
);

impl From<arka_domain::tasks::ContainerDbEngine> for ContainerDbEngineDto {
    fn from(e: arka_domain::tasks::ContainerDbEngine) -> Self {
        match e {
            arka_domain::tasks::ContainerDbEngine::MySql => Self::Mysql,
            arka_domain::tasks::ContainerDbEngine::Postgres => Self::Postgres,
        }
    }
}

impl From<ContainerDbEngineDto> for arka_domain::tasks::ContainerDbEngine {
    fn from(e: ContainerDbEngineDto) -> Self {
        match e {
            ContainerDbEngineDto::Mysql => Self::MySql,
            ContainerDbEngineDto::Postgres => Self::Postgres,
        }
    }
}

/// `'24h' | '7d' | '30d'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub enum MetricsHistoryRangeDto {
    #[cfg_attr(feature = "ipc", serde(rename = "24h"))]
    Day,
    #[cfg_attr(feature = "ipc", serde(rename = "7d"))]
    Week,
    #[cfg_attr(feature = "ipc", serde(rename = "30d"))]
    Month,
}

ipc_enum!(
    /// `'minute' | 'hour'`.
    HistoryResolutionDto { Minute, Hour }
);

/// One aggregated point of the metrics history.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MetricsPointDto {
    pub at: String,
    pub samples: u32,
    pub cpu_avg: f64,
    pub cpu_max: f64,
    pub memory_avg: f64,
    pub memory_max: f64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub memory_limit: Option<u64>,
    pub net_rx_bps: f64,
    pub net_tx_bps: f64,
    pub block_read_bps: f64,
    pub block_write_bps: f64,
}

/// `GetContainerMetricsHistory`.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MetricsHistoryDto {
    pub range: MetricsHistoryRangeDto,
    pub resolution: HistoryResolutionDto,
    /// Oldest first.
    pub points: Vec<MetricsPointDto>,
}

/// A database seen through `docker exec`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerDatabaseDto {
    pub name: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub size_bytes: Option<u64>,
}

ipc_enum!(
    /// `'stdout' | 'stderr'`.
    LogStreamDto { Stdout, Stderr }
);

/// One chunk of logs (lossy UTF-8). Never stored nor logged.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerLogChunkDto {
    pub stream: LogStreamDto,
    pub text: String,
}

ipc_enum!(
    /// `'finished' | 'closed' | 'error'`.
    LogsEndReasonDto {
        Finished,
        Closed,
        Error
    }
);

/// Sent once when a log stream ends.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerLogsEndDto {
    pub reason: LogsEndReasonDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub message: Option<String>,
}

/// `OpenContainerLogs`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ContainerLogsOpenedDto {
    pub logs_id: String,
}

/// A volume of the Docker engine of a server (RF-58, task wizard).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DockerVolumeDto {
    pub name: String,
    pub driver: String,
    pub mountpoint: String,
    pub users: Vec<VolumeUserDto>,
}

/// A container that mounts a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VolumeUserDto {
    pub name: String,
    pub running: bool,
}
