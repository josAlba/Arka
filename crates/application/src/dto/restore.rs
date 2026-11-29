//! Restores (SDD §14.9, §15): the wizard (plan, contents, preview), the history, the detail
//! and the `restore://*` events.

use arka_domain::DomainEvent;
use arka_domain::execution::{PhaseOutcome, RunError, RunErrorKind};
use arka_domain::restore::{
    ConflictPolicy, DbRestoreMode, ItemState, RestoreEvent, RestorePhase, RestorePhaseRecord,
    RestoreState,
};

use super::{AccessKindDto, RunErrorDto, SourceKindDto, VersionStatusDto, timestamp};

/// `'queued' | 'running' | 'succeeded' | 'partiallySucceeded' | 'failed' | 'cancelled'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum RestoreStateDto {
    Queued,
    Running,
    Succeeded,
    PartiallySucceeded,
    Failed,
    Cancelled,
}

impl From<RestoreState> for RestoreStateDto {
    fn from(s: RestoreState) -> Self {
        match s {
            RestoreState::Queued => Self::Queued,
            RestoreState::Running => Self::Running,
            RestoreState::Succeeded => Self::Succeeded,
            RestoreState::PartiallySucceeded => Self::PartiallySucceeded,
            RestoreState::Failed => Self::Failed,
            RestoreState::Cancelled => Self::Cancelled,
        }
    }
}

impl RestoreStateDto {
    /// Inverse of the persistence string (`RestoreState::as_str`).
    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "partially_succeeded" => Self::PartiallySucceeded,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => return None,
        })
    }
}

/// `'pending' | 'running' | 'succeeded' | 'failed' | 'skipped' | 'cancelled'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum RestoreItemStateDto {
    Pending,
    Running,
    Succeeded,
    Failed,
    Skipped,
    Cancelled,
}

impl From<&ItemState> for RestoreItemStateDto {
    fn from(s: &ItemState) -> Self {
        match s {
            ItemState::Pending => Self::Pending,
            ItemState::Running(_) => Self::Running,
            ItemState::Succeeded => Self::Succeeded,
            ItemState::Failed(_) => Self::Failed,
            ItemState::Skipped => Self::Skipped,
            ItemState::Cancelled => Self::Cancelled,
        }
    }
}

/// `'preparing' | 'safetyBackup' | 'fetching' | 'verifying' | 'restoring' | 'validating' |
/// 'cleanup'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum RestorePhaseDto {
    Preparing,
    SafetyBackup,
    Fetching,
    Verifying,
    Restoring,
    Validating,
    Cleanup,
}

impl From<RestorePhase> for RestorePhaseDto {
    fn from(p: RestorePhase) -> Self {
        match p {
            RestorePhase::Preparing => Self::Preparing,
            RestorePhase::SafetyBackup => Self::SafetyBackup,
            RestorePhase::Fetching => Self::Fetching,
            RestorePhase::Verifying => Self::Verifying,
            RestorePhase::Restoring => Self::Restoring,
            RestorePhase::Validating => Self::Validating,
            RestorePhase::Cleanup => Self::Cleanup,
        }
    }
}

/// `'createNew' | 'replaceExisting'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum DbRestoreModeDto {
    CreateNew,
    ReplaceExisting,
}

impl From<&DbRestoreMode> for DbRestoreModeDto {
    fn from(m: &DbRestoreMode) -> Self {
        match m {
            DbRestoreMode::CreateNew => Self::CreateNew,
            DbRestoreMode::ReplaceExisting { .. } => Self::ReplaceExisting,
        }
    }
}

/// `'skip' | 'overwrite' | 'keepBoth'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ConflictPolicyDto {
    Skip,
    Overwrite,
    KeepBoth,
}

impl From<ConflictPolicy> for ConflictPolicyDto {
    fn from(c: ConflictPolicy) -> Self {
        match c {
            ConflictPolicy::Skip => Self::Skip,
            ConflictPolicy::Overwrite => Self::Overwrite,
            ConflictPolicy::KeepBoth => Self::KeepBoth,
        }
    }
}

impl From<ConflictPolicyDto> for ConflictPolicy {
    fn from(c: ConflictPolicyDto) -> Self {
        match c {
            ConflictPolicyDto::Skip => Self::Skip,
            ConflictPolicyDto::Overwrite => Self::Overwrite,
            ConflictPolicyDto::KeepBoth => Self::KeepBoth,
        }
    }
}

/// Where an item writes.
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
pub enum RestoreTargetDto {
    Database {
        server_id: String,
        server_name: String,
        access: AccessKindDto,
        database: String,
        mode: DbRestoreModeDto,
        /// `None`: every table.
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        tables: Option<Vec<String>>,
        /// The SQLite database file written (`access: local | sftp`).
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        file: Option<String>,
    },
    LocalFolder {
        path: String,
        conflict: ConflictPolicyDto,
        subset: Vec<String>,
    },
    ServerFiles {
        server_id: String,
        server_name: String,
        access: AccessKindDto,
        root: String,
        conflict: ConflictPolicyDto,
        subset: Vec<String>,
    },
}

/// One phase of one item (a bar of the Gantt).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestorePhaseRecordDto {
    pub phase: RestorePhaseDto,
    pub started_at: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub finished_at: Option<String>,
    pub bytes: u64,
    pub items: u64,
    /// `'completed' | 'failed' | 'cancelled'`; absent while in progress.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub outcome: Option<String>,
}

impl From<&RestorePhaseRecord> for RestorePhaseRecordDto {
    fn from(p: &RestorePhaseRecord) -> Self {
        Self {
            phase: p.phase().into(),
            started_at: timestamp(p.started_at()),
            finished_at: p.finished_at().map(timestamp),
            bytes: p.bytes().bytes(),
            items: p.items(),
            outcome: p.outcome().map(|o| {
                match o {
                    PhaseOutcome::Completed => "completed",
                    PhaseOutcome::Failed => "failed",
                    PhaseOutcome::Cancelled => "cancelled",
                }
                .to_owned()
            }),
        }
    }
}

/// `RunError` as shown to the user.
#[must_use]
pub fn error_dto(e: &RunError) -> RunErrorDto {
    RunErrorDto {
        kind: match e.kind() {
            RunErrorKind::Transient => "transient",
            RunErrorKind::Permanent => "permanent",
            RunErrorKind::Cancelled => "cancelled",
        }
        .to_owned(),
        code: e.code().to_string(),
        message: e.message().to_owned(),
    }
}

/// An item of a restore with its result (a card of "Resultado").
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreItemDto {
    pub id: String,
    pub version_id: String,
    /// File name of the version (`2026-11-26_031500.zip`).
    pub version_file: String,
    pub version_created_at: String,
    pub kind: SourceKindDto,
    /// The plan that produced the version.
    pub plan_id: String,
    pub plan_name: String,
    pub target: RestoreTargetDto,
    /// The plan of the target resource (its line shows "Restaurando").
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub resource_plan_id: Option<String>,
    pub state: RestoreItemStateDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub phase: Option<RestorePhaseDto>,
    pub phases: Vec<RestorePhaseRecordDto>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub error: Option<RunErrorDto>,
    pub warnings: u32,
    /// Rows (database) or files restored.
    pub restored_items: u64,
    pub restored_bytes: u64,
    /// Files left untouched by the `skip` policy.
    pub skipped: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub duration_ms: Option<u64>,
}

/// A server of a restore.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreServerDto {
    pub id: String,
    pub name: String,
}

/// A row of the restore history.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreSummaryDto {
    pub id: String,
    pub created_at: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub started_at: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub finished_at: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub duration_ms: Option<u64>,
    pub state: RestoreStateDto,
    /// "Restaurar el servidor a un momento": the chosen instant.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub point_in_time: Option<String>,
    pub servers: Vec<RestoreServerDto>,
    pub kinds: Vec<SourceKindDto>,
    pub items: u32,
    pub succeeded: u32,
    pub failed: u32,
    /// "BD shop + ficheros /var/www".
    pub title: String,
    /// The protected versions of the safety backup ("Deshacer").
    pub safety_version_ids: Vec<String>,
}

/// The safety backup of a restore.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SafetyBackupDto {
    pub enabled: bool,
    pub run_ids: Vec<String>,
    /// Protected ("antes de restaurar"): restoring them undoes the restore.
    pub version_ids: Vec<String>,
}

/// `GetRestoreDetail`: the result cards, the Gantt of phases per item and the log.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreDetailDto {
    pub summary: RestoreSummaryDto,
    pub items: Vec<RestoreItemDto>,
    pub safety_backup: SafetyBackupDto,
    pub log_path: String,
    pub log: Vec<super::RunLogLineDto>,
}

/// `restore://progress`: one active item (ephemeral, ≤ 10 Hz).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreProgressDto {
    pub restore_id: String,
    pub item_id: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub server_id: Option<String>,
    /// The resource whose line shows "Restaurando".
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub plan_id: Option<String>,
    pub phase: RestorePhaseDto,
    pub bytes_done: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub bytes_total: Option<u64>,
    pub items_done: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub items_total: Option<u64>,
    pub throughput_bps: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub eta_s: Option<u64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub current_item: Option<String>,
}

/// `restore://state`: every transition of a job or of one of its items.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreStateEvent {
    pub restore_id: String,
    /// State of the job.
    pub state: RestoreStateDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub item_id: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub item_state: Option<RestoreItemStateDto>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub phase: Option<RestorePhaseDto>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub server_id: Option<String>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub plan_id: Option<String>,
}

impl RestoreStateEvent {
    /// The UI event of a restore domain event (`None` for other events and for
    /// `RestoreItemPhaseCompleted` / `RestoreSafetyBackupTaken`).
    #[must_use]
    pub fn from_event(event: &DomainEvent) -> Option<Self> {
        let DomainEvent::Restore(event) = event else {
            return None;
        };
        let restore_id = event.restore_id().to_string();
        let base = |state: RestoreStateDto| Self {
            restore_id: restore_id.clone(),
            state,
            item_id: None,
            item_state: None,
            phase: None,
            server_id: None,
            plan_id: None,
        };
        let id = |v: &dyn ToString| Some(v.to_string());
        Some(match event {
            RestoreEvent::RestoreQueued { .. } => base(RestoreStateDto::Queued),
            RestoreEvent::RestoreStarted { .. } => base(RestoreStateDto::Running),
            RestoreEvent::RestoreItemStarted {
                item_id,
                server_id,
                plan_id,
                ..
            } => Self {
                item_id: id(item_id),
                item_state: Some(RestoreItemStateDto::Running),
                server_id: server_id.map(|s| s.to_string()),
                plan_id: plan_id.map(|p| p.to_string()),
                ..base(RestoreStateDto::Running)
            },
            RestoreEvent::RestoreItemPhaseStarted { item_id, phase, .. } => Self {
                item_id: id(item_id),
                item_state: Some(RestoreItemStateDto::Running),
                phase: Some((*phase).into()),
                ..base(RestoreStateDto::Running)
            },
            RestoreEvent::RestoreItemSucceeded {
                item_id,
                server_id,
                plan_id,
                ..
            } => Self {
                item_id: id(item_id),
                item_state: Some(RestoreItemStateDto::Succeeded),
                server_id: server_id.map(|s| s.to_string()),
                plan_id: plan_id.map(|p| p.to_string()),
                ..base(RestoreStateDto::Running)
            },
            RestoreEvent::RestoreItemFailed {
                item_id,
                server_id,
                plan_id,
                ..
            } => Self {
                item_id: id(item_id),
                item_state: Some(RestoreItemStateDto::Failed),
                server_id: server_id.map(|s| s.to_string()),
                plan_id: plan_id.map(|p| p.to_string()),
                ..base(RestoreStateDto::Running)
            },
            RestoreEvent::RestoreSucceeded { .. } => base(RestoreStateDto::Succeeded),
            RestoreEvent::RestorePartiallySucceeded { .. } => {
                base(RestoreStateDto::PartiallySucceeded)
            }
            RestoreEvent::RestoreFailed { .. } => base(RestoreStateDto::Failed),
            RestoreEvent::RestoreCancelled { .. } => base(RestoreStateDto::Cancelled),
            RestoreEvent::RestoreItemPhaseCompleted { .. }
            | RestoreEvent::RestoreSafetyBackupTaken { .. } => return None,
        })
    }
}

/// A version on the timeline of the wizard ("Cuándo").
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreVersionPointDto {
    pub id: String,
    pub created_at: String,
    pub stored_size: u64,
    pub original_size: u64,
    pub pinned: bool,
    pub status: VersionStatusDto,
    /// `Available` versions only.
    pub restorable: bool,
    /// "42 tablas · 1,8 M filas" / "18.240 ficheros".
    pub contents: String,
    pub warnings: u32,
}

/// One lane of the timeline: a resource (plan) of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreLaneDto {
    pub plan_id: String,
    pub plan_name: String,
    pub kind: SourceKindDto,
    pub access: AccessKindDto,
    /// Database name or root path.
    pub title: String,
    /// Oldest first.
    pub versions: Vec<RestoreVersionPointDto>,
    /// The version `PointInTimeResolver` picks at `at` (none before the first one).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub selected_version_id: Option<String>,
}

/// `GetRestorePlan`: the lanes of a server and the versions picked at an instant.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestorePlanDto {
    pub server_id: String,
    pub server_name: String,
    pub at: String,
    pub lanes: Vec<RestoreLaneDto>,
    /// Seconds between the oldest and the newest picked versions.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub gap_seconds: Option<u64>,
    /// More than one hour apart: the UI warns.
    pub gap_warning: bool,
}

/// A table of a database version.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VersionTableDto {
    pub name: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub rows: Option<u64>,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub bytes: Option<u64>,
}

/// An entry of one folder of a files version (the tree of the wizard).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VersionEntryDto {
    pub name: String,
    /// Relative to the root of the version (`src/app`).
    pub path: String,
    pub is_dir: bool,
    /// Bytes (of every file below, for a folder).
    pub size: u64,
    /// Files below (1 for a file).
    pub files: u64,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub modified_at: Option<String>,
}

/// `GetVersionContents`: what a version contains, from its manifest and its entries.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VersionContentsDto {
    pub version_id: String,
    pub kind: SourceKindDto,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub database: Option<String>,
    /// Database versions: every table (and view) of the dump.
    pub tables: Vec<VersionTableDto>,
    /// Files versions: the folder listed (`""` = root).
    pub dir: String,
    pub entries: Vec<VersionEntryDto>,
    pub total_files: u64,
    pub total_bytes: u64,
}

/// What a restore item would do (step "Resumen" and the conflict counts).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestoreItemPreviewDto {
    /// Index in the request.
    pub index: u32,
    /// Why the item cannot be restored, if it cannot: the i18n key of the error
    /// (`errors.validation.restoreNotConfirmed`, `errors.connector`…).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub problem_key: Option<String>,
    /// Technical detail of the problem.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub problem_details: Option<String>,
    /// Database targets: whether the database exists now.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub database_exists: Option<bool>,
    /// Files that already exist at the target.
    pub conflicts: u64,
    /// The first conflicting paths (at most 20).
    pub conflict_samples: Vec<String>,
    /// Tables or files that will be written.
    pub writes: u64,
    pub bytes: u64,
    /// Replaces a database or overwrites files ("Restaurar" in red).
    pub destructive: bool,
    /// The plan the safety backup would run for this item.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub safety_plan_id: Option<String>,
    /// Free space where it writes (SDD §10.9), when it can be measured.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub free_bytes: Option<u64>,
    /// The folder whose file system was measured (the target or its nearest parent).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub space_path: Option<String>,
    /// `bytes` do not fit in `free_bytes`: `Preparing` would fail (`InsufficientSpace`).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub insufficient_space: bool,
}

/// `PreviewRestore`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RestorePreviewDto {
    pub items: Vec<RestoreItemPreviewDto>,
    /// Why the request is not valid as a whole (two items to the same place…): i18n key.
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub problem_key: Option<String>,
    /// A safety backup would run before restoring.
    pub safety_backup: bool,
    pub total_bytes: u64,
}
