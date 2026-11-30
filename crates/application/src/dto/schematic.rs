//! Main screen: the schematic of servers → resources → this Mac (the contract of `ui/src/lib/contracts.ts`).

use super::{AccessKindDto, DbEngine, Health, LineState, MacModel, RunOutcomeDto, SourceKindDto};
use super::{BreakdownItemDto, IdentityDto, ServerGroupDto, VersionDto};

/// The "Este Mac" hub node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct LocalNodeDto {
    pub host_name: String,
    pub model: MacModel,
    pub repository_path: String,
    pub mounted: bool,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub used_by_arka_bytes: u64,
    pub version_count: u64,
    pub active_runs: u32,
}

/// A server node.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ServerNodeDto {
    pub id: String,
    pub name: String,
    pub host: String,
    pub health: Health,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub latency_ms: Option<u32>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub offline_since: Option<String>,
    pub accesses: Vec<AccessKindDto>,
    /// Server group (absent = "Sin grupo").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub group_id: Option<String>,
    /// Colour (resolved: own → group → accent) and icon (SDD §6.13).
    pub identity: IdentityDto,
}

/// `ResourceNodeDto.lastRun`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct LastRunDto {
    pub at: String,
    pub outcome: RunOutcomeDto,
    pub duration_ms: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub error: Option<String>,
}

/// A resource node (= one backup plan = one line to the Mac).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ResourceNodeDto {
    /// = plan id.
    pub id: String,
    pub server_id: String,
    pub kind: SourceKindDto,
    pub access: AccessKindDto,
    /// `"shop"` | `"/var/www"`.
    pub title: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub engine: Option<DbEngine>,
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
    pub size_bytes: Option<u64>,
    /// Tables or files.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub item_count: Option<u64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub last_run: Option<LastRunDto>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub next_run_at: Option<String>,
    /// `"Cada día a las 03:15"`.
    pub schedule_label: String,
    pub versions_kept: u32,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub versions_max: Option<u32>,
    pub stored_bytes: u64,
    pub enabled: bool,
    pub line_state: LineState,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub active_run_id: Option<String>,
    /// Identity of its server (its line is painted with it).
    pub identity: IdentityDto,
    /// How the data travels from the server to this Mac (the transit lock, SDD §14.3).
    /// Absent for this same Mac.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub transit: Option<TransitDto>,
    /// Versions the verification found corrupt or missing (RF-22): the line warns.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub damaged_versions: u32,
    /// Its destinations (SDD §14.3: hovering a resource highlights them). Empty: only Este
    /// Mac.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub targets: Vec<ResourceTargetDto>,
    /// The removable volume of the source (SDD §6.3.1).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub source_volume: Option<SourceVolumeDto>,
    /// How its plan stores the versions (ADR-013): the "Incremental" badge.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub format: super::VersionFormatDto,
}

/// A destination of a resource.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ResourceTargetDto {
    pub destination_id: String,
    /// `primary` | `copy`.
    pub role: String,
}

/// The removable volume a source lives on.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SourceVolumeDto {
    pub label: String,
    pub mounted: bool,
    /// «Al conectarlo»: "Se copiará al conectarlo".
    pub when_connected: bool,
}

/// The channel of a server → Mac line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum TransitChannelDto {
    Ssh,
    SshTunnel,
    Tls,
    TlsIfOffered,
    Ftps,
    PlainFtp,
    PlainDatabase,
}

/// How safe a transit is (the three states of the lock, SDD §14.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum TransitSecurityDto {
    /// Encrypted to a verified server: closed lock.
    Verified,
    /// Encrypted, the certificate never checked: closed lock with a warning.
    Unverified,
    /// In clear, or it may be: open lock with an amber dot.
    Open,
}

/// The transit lock of a line: closed when the channel is `verified`, closed with a warning
/// when it is encrypted but `unverified`, open with an amber dot when it is (or may be) in
/// clear. `encrypted` is `security != open`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TransitDto {
    pub encrypted: bool,
    pub security: TransitSecurityDto,
    pub channel: TransitChannelDto,
}

impl TransitDto {
    /// The lock of an access (`None`: this same Mac).
    #[must_use]
    pub fn of(access: &arka_domain::inventory::Access) -> Option<Self> {
        use arka_domain::inventory::{TransitChannel as C, TransitSecurity as S};
        let channel = access.transit()?;
        let security = match access.transit_security()? {
            S::Verified => TransitSecurityDto::Verified,
            S::Unverified => TransitSecurityDto::Unverified,
            S::Open => TransitSecurityDto::Open,
        };
        Some(Self {
            encrypted: security != TransitSecurityDto::Open,
            security,
            channel: match channel {
                C::Ssh => TransitChannelDto::Ssh,
                C::SshTunnel => TransitChannelDto::SshTunnel,
                C::Tls => TransitChannelDto::Tls,
                C::TlsIfOffered => TransitChannelDto::TlsIfOffered,
                C::Ftps => TransitChannelDto::Ftps,
                C::PlainFtp => TransitChannelDto::PlainFtp,
                C::PlainDatabase => TransitChannelDto::PlainDatabase,
            },
        })
    }
}

/// Output of `GetSchematic`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SchematicDto {
    pub local_node: LocalNodeDto,
    pub servers: Vec<ServerNodeDto>,
    pub resources: Vec<ResourceNodeDto>,
    /// Server groups by position (empty: the schematic has no containers).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub groups: Vec<ServerGroupDto>,
    /// The destinations (fourth column, SDD §14.3). Only *Este Mac* → it lives in the Mac
    /// node and the schematic does not change.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub destinations: Vec<crate::storage::dto::DestinationDto>,
}

/// Output of `GetPlanDetail`: the side panel of a resource.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PlanDetailDto {
    pub resource: ResourceNodeDto,
    pub server: ServerNodeDto,
    /// `"Últimas 7 copias"` (already formatted).
    pub retention_label: String,
    /// Newest first, deleted included (timeline).
    pub versions: Vec<VersionDto>,
    /// Biggest first.
    pub breakdown: Vec<BreakdownItemDto>,
}
