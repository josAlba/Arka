//! Read side: ports over the read models (`rm_*`), implemented in SQL by the infrastructure.
//! They return rows already shaped for the screens; the query handlers only add what needs
//! the clock, the settings or a domain rule (line state, labels, absolute paths).

use arka_domain::execution::RunState;
use arka_domain::inventory::IdentityResolver;
use arka_domain::inventory::ServerHealth;
use arka_domain::shared::{
    Appearance, ByteSize, IdentityColor, PlanId, RunId, ServerGroupId, ServerId,
};
use arka_domain::tasks::{RetentionPolicy, Schedule, SourceKind};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::RepoError;
use crate::dto::{
    AccessKindDto, ActivityCategory, ActivityCursor, ActivityLevel, ActivityPage, BreakdownItemDto,
    DbEngine, FinishedRunDto, IdentityDto, Page, ResourceTargetDto, SourceKindDto, TransitDto,
    VersionDto, VersionStatusDto,
};
use arka_domain::inventory::AccessKind;
use arka_domain::storage::VolumeUuid;

/// A server as projected in `rm_schematic_nodes` / `rm_servers`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerRow {
    pub id: ServerId,
    pub name: String,
    pub host: String,
    pub tags: Vec<String>,
    pub health: ServerHealth,
    pub latency_ms: Option<u32>,
    pub offline_since: Option<DateTime<Utc>>,
    pub accesses: Vec<AccessKind>,
    /// Live plans of the server.
    pub plan_count: u32,
    /// Server group (`None` = "Sin grupo").
    pub group_id: Option<ServerGroupId>,
    /// Own colour and icon (SDD §6.10.1).
    pub appearance: Appearance,
    /// Colour of its group (denormalised by the projection), for the inheritance.
    pub group_color: Option<IdentityColor>,
}

/// A server group as projected in `rm_server_groups` (counts and state are aggregated by
/// the query handlers from `rm_servers` / `rm_resources`, they move with the clock).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerGroupRow {
    pub id: ServerGroupId,
    pub name: String,
    pub appearance: Appearance,
    pub position: u32,
}

/// The last finished (succeeded or failed) run of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastRunRow {
    pub run_id: RunId,
    pub finished_at: DateTime<Utc>,
    pub succeeded: bool,
    pub duration_ms: u64,
    /// Message of the error when it failed.
    pub error: Option<String>,
    /// Warnings of the version it produced.
    pub warnings: u32,
}

/// The run of a plan that is not terminal yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ActiveRunRow {
    pub run_id: RunId,
    pub state: RunState,
}

/// The removable volume a source lives on, as the read model keeps it (the mount state is
/// live: the queries compare it with the `VolumeWatcher`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceVolumeRow {
    pub uuid: VolumeUuid,
    pub label: String,
    /// «Al conectarlo».
    pub when_connected: bool,
}

/// A plan with everything the schematic, the task list and the side panel need.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResourceRow {
    pub plan_id: PlanId,
    pub plan_name: String,
    pub server_id: ServerId,
    pub kind: SourceKind,
    pub access: AccessKind,
    /// Database name or root path.
    pub title: String,
    pub engine: Option<DbEngine>,
    pub engine_version: Option<String>,
    /// Size of the source at the last run (estimate or dump size).
    pub size_bytes: Option<u64>,
    /// Tables or files at the last run.
    pub item_count: Option<u64>,
    pub schedule: Schedule,
    pub retention: RetentionPolicy,
    pub enabled: bool,
    pub next_run_at: Option<DateTime<Utc>>,
    pub last_run: Option<LastRunRow>,
    /// When the last successful run finished.
    pub last_success_at: Option<DateTime<Utc>>,
    pub active_run: Option<ActiveRunRow>,
    /// Available versions.
    pub versions_kept: u32,
    /// Stored size of the available versions.
    pub stored_bytes: ByteSize,
    /// The last retention raised `RetentionQuotaExceeded` (cleared by the next one that fits).
    pub quota_exceeded: bool,
    /// Versions the verification found corrupt or missing (RF-22).
    pub damaged_versions: u32,
    /// How the plan stores its versions (ADR-013).
    pub format: arka_domain::shared::VersionFormat,
    /// The lock of the server → Mac line (SDD §14.3), projected from the access the plan uses.
    pub transit: Option<TransitDto>,
    /// The destinations of the plan (`[]` = *Este Mac* only).
    pub targets: Vec<ResourceTargetDto>,
    /// The removable volume of its source, if any.
    pub source_volume: Option<SourceVolumeRow>,
}

/// Totals of the repository (Mac node).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RepositoryUsage {
    pub used_bytes: ByteSize,
    /// Available versions.
    pub version_count: u64,
}

#[async_trait]
pub trait SchematicReader: Send + Sync {
    async fn servers(&self) -> Result<Vec<ServerRow>, RepoError>;
    /// Server groups, by position.
    async fn server_groups(&self) -> Result<Vec<ServerGroupRow>, RepoError>;
    async fn server(&self, id: ServerId) -> Result<Option<ServerRow>, RepoError>;
    /// Live plans.
    async fn resources(&self) -> Result<Vec<ResourceRow>, RepoError>;
    async fn resource(&self, plan: PlanId) -> Result<Option<ResourceRow>, RepoError>;
    async fn repository_usage(&self) -> Result<RepositoryUsage, RepoError>;
    /// Tables (by size) or file types / folders of the last run of a plan, biggest first.
    async fn breakdown(&self, plan: PlanId) -> Result<Vec<BreakdownItemDto>, RepoError>;
}

/// Page request (0-based).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PageRequest {
    pub page: u32,
    pub page_size: u32,
}

impl PageRequest {
    pub const MAX_PAGE_SIZE: u32 = 500;

    #[must_use]
    pub const fn first(page_size: u32) -> Self {
        Self { page: 0, page_size }
    }

    /// Rows to skip.
    #[must_use]
    pub const fn offset(&self) -> u64 {
        self.page as u64 * self.page_size as u64
    }
}

impl Default for PageRequest {
    fn default() -> Self {
        Self::first(50)
    }
}

/// Filters of the registry of copies. Every field is optional (AND).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionFilter {
    pub plan_id: Option<PlanId>,
    pub server_id: Option<ServerId>,
    /// Only these servers (a server group); `None` = any. An empty list matches nothing.
    pub server_ids: Option<Vec<ServerId>>,
    pub kind: Option<SourceKindDto>,
    pub statuses: Vec<VersionStatusDto>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub pinned_only: bool,
    /// Free text over plan, server and file names.
    pub search: Option<String>,
}

/// Filters of the activity log.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActivityFilter {
    pub categories: Vec<ActivityCategory>,
    pub min_level: Option<ActivityLevel>,
    pub server_id: Option<ServerId>,
    /// Only these servers (a server group); `None` = any. An empty list matches nothing.
    pub server_ids: Option<Vec<ServerId>>,
    pub plan_id: Option<PlanId>,
    pub run_id: Option<RunId>,
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub search: Option<String>,
}

/// One page of the activity log: `limit` rows after `cursor` (`None` = from the newest).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase", default)
)]
pub struct ActivityPageRequest {
    pub limit: u32,
    pub cursor: Option<ActivityCursor>,
}

impl ActivityPageRequest {
    pub const MAX_PAGE_SIZE: u32 = PageRequest::MAX_PAGE_SIZE;

    #[must_use]
    pub const fn first(limit: u32) -> Self {
        Self {
            limit,
            cursor: None,
        }
    }

    /// At least one row, at most [`Self::MAX_PAGE_SIZE`].
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            limit: self.limit.clamp(1, Self::MAX_PAGE_SIZE),
            cursor: self.cursor,
        }
    }
}

impl Default for ActivityPageRequest {
    fn default() -> Self {
        Self::first(50)
    }
}

/// Filters of the finished runs (all optional except `from`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinishedRunFilter {
    /// Runs that ended at or after this instant.
    pub from: DateTime<Utc>,
    /// Empty = every server.
    pub server_ids: Vec<ServerId>,
    /// Empty = every plan.
    pub plan_ids: Vec<PlanId>,
}

#[async_trait]
pub trait CatalogReader: Send + Sync {
    /// Newest first. `absolute_path` may be left empty: the handler fills it.
    async fn list_versions(
        &self,
        filter: &VersionFilter,
        page: PageRequest,
    ) -> Result<Page<VersionDto>, RepoError>;

    /// Runs that ended (succeeded, failed or cancelled), oldest first.
    async fn finished_runs(
        &self,
        filter: &FinishedRunFilter,
    ) -> Result<Vec<FinishedRunDto>, RepoError>;
}

#[async_trait]
pub trait ActivityReader: Send + Sync {
    /// Newest first, paginated by `(ts, id)` (keyset: no `OFFSET` and no `COUNT(*)`).
    async fn list_activity(
        &self,
        filter: &ActivityFilter,
        page: ActivityPageRequest,
    ) -> Result<ActivityPage, RepoError>;
}

/// Mapping helpers for readers.
impl ServerRow {
    #[must_use]
    pub fn access_dtos(&self) -> Vec<AccessKindDto> {
        self.accesses.iter().copied().map(Into::into).collect()
    }

    /// Resolved identity: own colour → group colour → accent, and its own icon.
    #[must_use]
    pub fn identity(&self) -> IdentityDto {
        IdentityDto::new(
            IdentityResolver::color_for(self.appearance.color, self.group_color),
            self.appearance.icon,
        )
    }
}

impl ServerGroupRow {
    /// Resolved identity: own colour → accent, and its own icon.
    #[must_use]
    pub fn identity(&self) -> IdentityDto {
        IdentityDto::new(
            IdentityResolver::color_for_group(self.appearance.color),
            self.appearance.icon,
        )
    }
}
