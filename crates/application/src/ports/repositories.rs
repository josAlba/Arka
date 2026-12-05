//! Write side: repositories of the aggregates, the outbox and the settings.
//!
//! ## Contract of `save` (every repository)
//!
//! 1. Takes the pending events with `pull_events()`.
//! 2. Optimistic concurrency: `aggregate.version()` must equal the stored version (`0` means
//!    "new": insert; a row that already exists is a conflict). Otherwise → [`RepoError::Conflict`].
//! 3. Persists the aggregate **and** its events in the outbox in one transaction, storing
//!    `version + 1`.
//! 4. Replaces the in-memory aggregate with its copy at `version + 1`
//!    ([`Versioned::with_version`]) so the caller can keep mutating and saving it.
//!
//! `Server`, `BackupPlan` and `BackupVersion` carry a version; `BackupRun` (mutated only by its
//! pipeline, or by `CancelRun` while queued) does not, so its repository may simply overwrite
//! (last write wins). A `BackupVersion` is written by many components at once (retention, the
//! synchronizer, the verification, transfers, the commands): they re-read and retry on a
//! conflict (`catalog_update::update_version`).
//!
//! Name uniqueness is checked by the handlers with the finders; a unique index in the
//! backend may still reject a race with `RepoError::Conflict`.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::path::PathBuf;

use arka_domain::DomainEvent;
use arka_domain::catalog::{BackupVersion, VersionParts};
use arka_domain::execution::BackupRun;
use arka_domain::inventory::{
    SecretRef, Server, ServerGroup, ServerGroupName, ServerGroupParts, ServerName, ServerParts,
};
use arka_domain::shared::{DestinationId, PlanId, RunId, ServerGroupId, ServerId, VersionId};
use arka_domain::tasks::{BackupPlan, PlanName, PlanParts, RepoSubdir};
use async_trait::async_trait;

use super::RepoError;
use crate::ops::ports::{NotificationPrefs, VerificationSchedule};

/// Aggregates with an optimistic-concurrency version.
pub trait Versioned: Sized {
    fn version(&self) -> u64;
    /// The same aggregate at another version (no pending events).
    #[must_use]
    fn with_version(self, version: u64) -> Self;
}

impl Versioned for Server {
    fn version(&self) -> u64 {
        Self::version(self)
    }

    fn with_version(self, version: u64) -> Self {
        Self::restore(ServerParts {
            id: self.id(),
            name: self.name().clone(),
            host: self.host().clone(),
            accesses: self.accesses().to_vec(),
            tags: self.tags().to_vec(),
            group: self.group(),
            appearance: self.appearance(),
            bandwidth: self.bandwidth().cloned(),
            health: self.health(),
            version,
        })
    }
}

impl Versioned for ServerGroup {
    fn version(&self) -> u64 {
        Self::version(self)
    }

    fn with_version(self, version: u64) -> Self {
        Self::restore(ServerGroupParts {
            id: self.id(),
            name: self.name().clone(),
            appearance: self.appearance(),
            position: self.position(),
            version,
        })
    }
}

impl Versioned for BackupPlan {
    fn version(&self) -> u64 {
        Self::version(self)
    }

    fn with_version(self, version: u64) -> Self {
        Self::restore(PlanParts {
            id: self.id(),
            name: self.name().clone(),
            server: self.server_id(),
            source: self.source().clone(),
            schedule: self.schedule().clone(),
            misfire: self.misfire_policy(),
            retention: *self.retention(),
            options: self.options().clone(),
            repo_subdir: self.repo_subdir().clone(),
            enabled: self.is_enabled(),
            deleted: self.is_deleted(),
            version,
            targets: self.targets().clone(),
        })
    }
}

/// Runs have no `version` field in the domain: the repository tracks it by the number of
/// saves. `BackupRun` is only mutated by its pipeline (and by `CancelRun` while queued), so
/// the run repository may implement a simple "last write wins" and ignore it.
impl Versioned for BackupRun {
    fn version(&self) -> u64 {
        0
    }

    fn with_version(self, _version: u64) -> Self {
        self
    }
}

impl Versioned for BackupVersion {
    fn version(&self) -> u64 {
        Self::version(self)
    }

    fn with_version(self, version: u64) -> Self {
        Self::restore(VersionParts {
            id: self.id(),
            plan: self.plan_id(),
            server: self.server_id(),
            run: self.run_id(),
            kind: self.kind(),
            created_at: self.created_at(),
            file: self.file().clone(),
            original_size: self.original_size(),
            stored_size: self.stored_size(),
            sha256: self.sha256().clone(),
            contents: self.contents().clone(),
            warnings: self.warnings(),
            pinned: self.is_pinned(),
            status: self.status(),
            last_verified_at: self.last_verified_at(),
            copies: self.copies().to_vec(),
            dedup: self.dedup().copied(),
            version,
        })
    }
}

#[async_trait]
pub trait ServerRepository: Send + Sync {
    async fn get(&self, id: ServerId) -> Result<Option<Server>, RepoError>;
    /// Case-insensitive lookup by name (names are unique across the inventory).
    async fn find_by_name(&self, name: &ServerName) -> Result<Option<Server>, RepoError>;
    async fn list(&self) -> Result<Vec<Server>, RepoError>;
    /// See the module docs.
    async fn save(&self, server: &mut Server) -> Result<(), RepoError>;
    /// Removes the row and stores the pending events (`ServerRemoved`) in the outbox, in one
    /// transaction. Call it after `Server::remove`.
    async fn delete(&self, server: &mut Server) -> Result<(), RepoError>;
}

/// Server groups (SDD §6.10). `save` follows the module contract; `delete` removes the row
/// and stores its pending events (`ServerGroupDeleted`). Servers reference groups by id: the
/// handler moves them to "Sin grupo" before deleting, in the same transaction.
#[async_trait]
pub trait ServerGroupRepository: Send + Sync {
    async fn get(&self, id: ServerGroupId) -> Result<Option<ServerGroup>, RepoError>;
    /// Case-insensitive lookup by name (names are unique).
    async fn find_by_name(&self, name: &ServerGroupName) -> Result<Option<ServerGroup>, RepoError>;
    /// Every group, by position.
    async fn list(&self) -> Result<Vec<ServerGroup>, RepoError>;
    async fn save(&self, group: &mut ServerGroup) -> Result<(), RepoError>;
    async fn delete(&self, group: &mut ServerGroup) -> Result<(), RepoError>;
}

#[async_trait]
pub trait PlanRepository: Send + Sync {
    /// Also returns deleted plans (`is_deleted()`); handlers treat them as not found.
    async fn get(&self, id: PlanId) -> Result<Option<BackupPlan>, RepoError>;
    /// Live (not deleted) plan of `server` with that name (case-insensitive).
    async fn find_by_name(
        &self,
        server: ServerId,
        name: &PlanName,
    ) -> Result<Option<BackupPlan>, RepoError>;
    /// Live plans of a server.
    async fn list_by_server(&self, server: ServerId) -> Result<Vec<BackupPlan>, RepoError>;
    /// Every live plan.
    async fn list(&self) -> Result<Vec<BackupPlan>, RepoError>;
    /// Repository folders already used by any plan, deleted ones included (their versions
    /// stay on disk).
    async fn taken_subdirs(&self) -> Result<Vec<RepoSubdir>, RepoError>;
    /// See the module docs. `DeletePlan` is a soft delete: the plan is saved with
    /// `is_deleted() == true`.
    async fn save(&self, plan: &mut BackupPlan) -> Result<(), RepoError>;
}

#[async_trait]
pub trait RunRepository: Send + Sync {
    async fn get(&self, id: RunId) -> Result<Option<BackupRun>, RepoError>;
    /// The non-terminal run (`Queued`, `Running`, `Retrying` or `Cancelling`) of a plan.
    async fn find_active_by_plan(&self, plan: PlanId) -> Result<Option<BackupRun>, RepoError>;
    /// Every non-terminal run (recovery at start-up, active count of the Mac node).
    async fn list_active(&self) -> Result<Vec<BackupRun>, RepoError>;
    /// See the module docs (persists `runs` + `run_phases` + outbox).
    async fn save(&self, run: &mut BackupRun) -> Result<(), RepoError>;
}

#[async_trait]
pub trait VersionRepository: Send + Sync {
    async fn get(&self, id: VersionId) -> Result<Option<BackupVersion>, RepoError>;
    /// Every version of a plan, any status (rows are never deleted).
    async fn list_by_plan(&self, plan: PlanId) -> Result<Vec<BackupVersion>, RepoError>;
    /// The versions (not deleted) with a copy in `destination`, filtered in one query: the
    /// maximum space and `GetDedupRepository` never list every plan to find them.
    async fn list_by_destination(
        &self,
        destination: DestinationId,
    ) -> Result<Vec<BackupVersion>, RepoError>;
    /// Whether `destination` keeps any incremental version (the cheap check before reading a
    /// deduplicated repository).
    async fn has_dedup_versions(&self, destination: DestinationId) -> Result<bool, RepoError>;
    /// See the module docs.
    async fn save(&self, version: &mut BackupVersion) -> Result<(), RepoError>;
}

/// Appends events that do not belong to an aggregate (e.g. `RetentionQuotaExceeded`).
#[async_trait]
pub trait OutboxWriter: Send + Sync {
    async fn append(&self, events: Vec<DomainEvent>) -> Result<(), RepoError>;
}

/// Global settings (table `settings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// Absolute path of the repository root (`~/ArkaBackups` expanded).
    pub repository_root: PathBuf,
    /// `None`: the default staging folder.
    pub staging_dir: Option<PathBuf>,
    /// Global concurrency (default 4).
    pub max_concurrent_runs: u8,
    /// Concurrency per server (default 1).
    pub max_runs_per_server: u8,
    /// `min_keep` of new retention policies (default 1).
    pub default_min_keep: NonZeroU32,
    /// Concurrency of some servers, overriding `max_runs_per_server` (a slow server can have
    /// a lower limit). Only the overrides are kept.
    pub server_concurrency: BTreeMap<ServerId, u8>,
    /// Days the detailed log of each run is kept (default 90, SDD §8.2).
    pub run_log_retention_days: u16,
    /// Which notifications the user wants (RF-21).
    pub notifications: NotificationPrefs,
    /// Where the webhook URL lives in the keychain (`None`: no webhook).
    pub webhook: Option<SecretRef>,
    /// The webhook URL without its secrets, to show it (`https://hooks.example.com/…`).
    pub webhook_display: Option<String>,
    /// When the periodic verification of the versions runs (RF-22).
    pub verification: VerificationSchedule,
    /// The global thresholds of the space watch (SDD §10.9), overridable per subject.
    pub space: arka_domain::ops::LowSpacePolicy,
    /// When the Dock shows Arka (macOS, SDD §14.15).
    pub dock_icon: crate::background::ports::DockIcon,
    /// Started with the session (login item, always `--hidden`): also open the window.
    /// `false` (the default): only the menu bar icon.
    pub open_window_at_login: bool,
}

impl Settings {
    pub const DEFAULT_MAX_CONCURRENT_RUNS: u8 = 4;
    pub const DEFAULT_MAX_RUNS_PER_SERVER: u8 = 1;
    pub const MAX_CONCURRENCY: u8 = 16;
    pub const DEFAULT_RUN_LOG_RETENTION_DAYS: u16 = 90;
    pub const MAX_RUN_LOG_RETENTION_DAYS: u16 = 3650;

    /// Defaults for a repository root.
    #[must_use]
    pub fn with_root(repository_root: PathBuf) -> Self {
        Self {
            repository_root,
            staging_dir: None,
            max_concurrent_runs: Self::DEFAULT_MAX_CONCURRENT_RUNS,
            max_runs_per_server: Self::DEFAULT_MAX_RUNS_PER_SERVER,
            default_min_keep: NonZeroU32::MIN,
            server_concurrency: BTreeMap::new(),
            run_log_retention_days: Self::DEFAULT_RUN_LOG_RETENTION_DAYS,
            notifications: NotificationPrefs::default(),
            webhook: None,
            webhook_display: None,
            verification: VerificationSchedule::default(),
            space: arka_domain::ops::LowSpacePolicy::default(),
            dock_icon: crate::background::ports::DockIcon::default(),
            open_window_at_login: false,
        }
    }

    /// The concurrency limit of a server (its override, or `max_runs_per_server`).
    #[must_use]
    pub fn server_limit(&self, server: ServerId) -> u8 {
        self.server_concurrency
            .get(&server)
            .copied()
            .unwrap_or(self.max_runs_per_server)
    }
}

#[async_trait]
pub trait SettingsRepository: Send + Sync {
    /// The stored settings, or the defaults if never saved.
    async fn get(&self) -> Result<Settings, RepoError>;
    async fn save(&self, settings: &Settings) -> Result<(), RepoError>;
}
