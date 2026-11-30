//! Enumerations of the UI contract (string unions in TypeScript).

use arka_domain::catalog::VersionStatus;
use arka_domain::execution::{RunPhase, RunState, RunTrigger};
use arka_domain::inventory::{AccessKind, ServerHealth};
use arka_domain::shared::VersionFormat;
use arka_domain::tasks::SourceKind;

/// `'online' | 'degraded' | 'offline' | 'unknown'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum Health {
    Online,
    Degraded,
    Offline,
    Unknown,
}

impl From<ServerHealth> for Health {
    fn from(h: ServerHealth) -> Self {
        match h {
            ServerHealth::Online => Self::Online,
            ServerHealth::Degraded => Self::Degraded,
            ServerHealth::Offline => Self::Offline,
            ServerHealth::Unknown => Self::Unknown,
        }
    }
}

/// `'mysql' | 'postgres' | 'sftp' | 'ftp' | 'local' | 'docker'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "lowercase")
)]
pub enum AccessKindDto {
    Mysql,
    Postgres,
    Sftp,
    Ftp,
    Local,
    /// Docker engine (Containers tab, read-only) and its volumes (RF-58).
    Docker,
    /// MongoDB (RF-56).
    Mongo,
    /// Redis (RF-57).
    Redis,
}

impl From<AccessKind> for AccessKindDto {
    fn from(k: AccessKind) -> Self {
        match k {
            AccessKind::MySql => Self::Mysql,
            AccessKind::Postgres => Self::Postgres,
            AccessKind::Sftp => Self::Sftp,
            AccessKind::Ftp => Self::Ftp,
            AccessKind::Local => Self::Local,
            AccessKind::Docker => Self::Docker,
            AccessKind::Mongo => Self::Mongo,
            AccessKind::Redis => Self::Redis,
        }
    }
}

impl From<AccessKindDto> for AccessKind {
    fn from(k: AccessKindDto) -> Self {
        match k {
            AccessKindDto::Mysql => Self::MySql,
            AccessKindDto::Postgres => Self::Postgres,
            AccessKindDto::Sftp => Self::Sftp,
            AccessKindDto::Ftp => Self::Ftp,
            AccessKindDto::Local => Self::Local,
            AccessKindDto::Docker => Self::Docker,
            AccessKindDto::Mongo => Self::Mongo,
            AccessKindDto::Redis => Self::Redis,
        }
    }
}

/// State of a resource → Mac line (SDD §14.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum LineState {
    /// A restore job writes into this resource (SDD §14.3): it beats every other state.
    Restoring,
    Copying,
    Healthy,
    Pending,
    Warning,
    Error,
    Offline,
    Disabled,
}

/// What Preparing is doing now (SDD §10.4): the long steps before the copy starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum PreparingStepDto {
    /// Resolving the access and opening the connection.
    Connecting,
    /// Walking the file tree of the source.
    Listing,
    /// Estimating the size of the database.
    EstimatingDatabase,
    /// Checking the primary destination and its free space.
    CheckingDestination,
    /// Running the script before the copy.
    RunningHook,
}

/// `'preparing' | … | 'cleanup'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum RunPhaseDto {
    Preparing,
    Extracting,
    Compressing,
    Verifying,
    Storing,
    Cataloging,
    Retention,
    Cleanup,
}

impl From<RunPhase> for RunPhaseDto {
    fn from(p: RunPhase) -> Self {
        match p {
            RunPhase::Preparing => Self::Preparing,
            RunPhase::Extracting => Self::Extracting,
            RunPhase::Compressing => Self::Compressing,
            RunPhase::Verifying => Self::Verifying,
            RunPhase::Storing => Self::Storing,
            RunPhase::Cataloging => Self::Cataloging,
            RunPhase::Retention => Self::Retention,
            RunPhase::Cleanup => Self::Cleanup,
        }
    }
}

/// `'mac-mini' | 'macbook' | 'imac' | 'mac-studio' | 'mac-pro' | 'windows-pc' | 'other'`.
/// The family of this computer (the local node of the schematic); `windows-pc` is any PC
/// running Windows, `other` an unknown Mac (or another system).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "kebab-case")
)]
pub enum MacModel {
    MacMini,
    Macbook,
    Imac,
    MacStudio,
    MacPro,
    WindowsPc,
    #[default]
    Other,
}

/// `'database' | 'files'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum SourceKindDto {
    Database,
    Files,
}

/// How a version is stored (ADR-013): `'zip' | 'dedup'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum VersionFormatDto {
    /// A self-contained zip.
    #[default]
    Zip,
    /// Incremental and deduplicated (its file is its tree, `….tree.zst`).
    Dedup,
}

impl From<VersionFormat> for VersionFormatDto {
    fn from(f: VersionFormat) -> Self {
        match f {
            VersionFormat::Zip => Self::Zip,
            VersionFormat::Dedup => Self::Dedup,
        }
    }
}

impl From<SourceKind> for SourceKindDto {
    fn from(k: SourceKind) -> Self {
        match k {
            SourceKind::Database => Self::Database,
            SourceKind::Files => Self::Files,
        }
    }
}

/// `'mysql' | 'postgres' | 'sqlite'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "lowercase")
)]
pub enum DbEngine {
    Mysql,
    Postgres,
    Sqlite,
    /// MongoDB (`mongodump --archive --gzip`).
    Mongodb,
    /// Redis (an RDB file).
    Redis,
}

impl DbEngine {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::Postgres => "postgres",
            Self::Sqlite => "sqlite",
            Self::Mongodb => "mongodb",
            Self::Redis => "redis",
        }
    }
}

/// Outcome of the last finished run of a resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum RunOutcomeDto {
    Succeeded,
    Failed,
    /// Succeeded, but the version has warnings (files that vanished during the copy).
    Warnings,
}

/// `RunStateEvent.state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum RunStateDto {
    Queued,
    Running,
    Retrying,
    Succeeded,
    Failed,
    Cancelling,
    Cancelled,
    Skipped,
}

impl From<RunState> for RunStateDto {
    fn from(s: RunState) -> Self {
        match s {
            RunState::Queued => Self::Queued,
            RunState::Running => Self::Running,
            RunState::Retrying => Self::Retrying,
            RunState::Succeeded => Self::Succeeded,
            RunState::Failed => Self::Failed,
            RunState::Cancelling => Self::Cancelling,
            RunState::Cancelled => Self::Cancelled,
            RunState::Skipped => Self::Skipped,
        }
    }
}

/// `'available' | 'missing' | 'corrupt' | 'deleted'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum VersionStatusDto {
    Available,
    Missing,
    Corrupt,
    Deleted,
}

impl From<&VersionStatus> for VersionStatusDto {
    fn from(s: &VersionStatus) -> Self {
        match s {
            VersionStatus::Available => Self::Available,
            VersionStatus::Missing => Self::Missing,
            VersionStatus::Corrupt => Self::Corrupt,
            VersionStatus::Deleted { .. } => Self::Deleted,
        }
    }
}

/// `'manual' | 'scheduled' | 'retry'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum TriggerDto {
    Manual,
    Scheduled,
    Retry,
}

impl From<&RunTrigger> for TriggerDto {
    fn from(t: &RunTrigger) -> Self {
        match t {
            RunTrigger::Manual => Self::Manual,
            RunTrigger::Scheduled { .. } => Self::Scheduled,
            RunTrigger::Retry { .. } => Self::Retry,
        }
    }
}

/// `'run' | 'retention' | 'health' | 'config' | 'system'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ActivityCategory {
    Run,
    Retention,
    Health,
    Config,
    System,
    /// Restores (SDD §6.12): "Restauración" in the registry.
    Restore,
    /// Terminal sessions (SDD §14.11): when and where, never what was typed.
    Terminal,
    /// Git repositories of the servers and the operations on them (SDD §6.14).
    Git,
    /// The file explorer of a server (SDD §14.12): uploads, deletions, renames and edits
    /// (path and size, never the content).
    Files,
    /// Actions of the user on containers and opened logs (RF-32; never their content).
    Containers,
}

/// `'info' | 'warn' | 'error'`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum ActivityLevel {
    Info,
    Warn,
    Error,
}

/// Kind of an entry when browsing a remote tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum EntryKind {
    File,
    Directory,
    Symlink,
}

/// Table or view (database browser).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum TableKind {
    Table,
    View,
    /// A MongoDB collection (or a Redis logical database).
    Collection,
}
