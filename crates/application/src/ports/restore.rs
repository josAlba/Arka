//! Ports of the restores (SDD §11.5): reading versions, writing databases and files back,
//! the restore jobs and the runtime that executes them.

use std::any::Any;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use arka_domain::inventory::AccessKind;
use arka_domain::restore::{DbRestoreMode, RestoreJob};
use arka_domain::shared::{PlanId, RestoreId, RunId, ServerId};
use arka_domain::tasks::{DbName, RemotePath, TableFilter};
use arka_time::Timestamp;
use async_trait::async_trait;
use futures::io::AsyncRead;

use super::{
    ArchiveError, ConnectorError, ConnectorErrorKind, EntryMeta, PageRequest, RepoError,
    ResolvedAccess, TransferContext,
};
use crate::dto::RestoreSummaryDto;
use crate::error::AppError;

// --- Reading a version -----------------------------------------------------------------------

/// What an entry of a version is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveEntryKind {
    File,
    Dir,
    /// A symbolic link inside the root (relative target).
    Symlink {
        target: String,
    },
}

/// An entry of a version (zip), already checked against *zip slip*.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntryInfo {
    /// Safe relative path, `/`-separated (`files/a/b.txt`, `db/shop.sql`).
    pub path: String,
    pub kind: ArchiveEntryKind,
    pub size: u64,
    pub modified: Option<Timestamp>,
    pub unix_mode: Option<u32>,
}

/// A table of the `manifest.json` of a database version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestTable {
    pub name: String,
    pub rows: Option<u64>,
    pub bytes: Option<u64>,
}

/// What the `manifest.json` of a version says (SDD §12.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VersionManifest {
    /// `database` or `files`.
    pub kind: String,
    pub database: Option<String>,
    /// Per table (versions made before the restore existed only have the totals).
    pub tables: Vec<ManifestTable>,
    pub total_tables: Option<u64>,
    pub total_rows: Option<u64>,
    /// Tables dumped without rows.
    pub excluded_data: Vec<String>,
    pub files: Option<u64>,
}

/// An open version: its checked entries, streamed one at a time.
#[async_trait]
pub trait ArchiveEntries: Send + Sync {
    fn entries(&self) -> &[ArchiveEntryInfo];
    /// Streams entry `index` of [`Self::entries`]. A damaged entry ends with an error.
    async fn read(&self, index: usize) -> Result<Box<dyn AsyncRead + Unpin + Send>, ArchiveError>;
    /// The parsed `manifest.json` (`None` if the version has none).
    async fn manifest(&self) -> Result<Option<VersionManifest>, ArchiveError>;
}

/// Streaming reader of the versions (zips). An entry that escapes the root (absolute path,
/// `..`, a link outside) makes [`Self::open`] fail with [`ArchiveError::Corrupt`].
#[async_trait]
pub trait ArchiveReader: Send + Sync {
    async fn open(&self, version: &Path) -> Result<Box<dyn ArchiveEntries>, ArchiveError>;
}

/// Reads a version whatever its format (ADR-013 §7): a zip already fetched to this
/// computer, or a deduplicated version straight from its repository. Restoring, and every
/// other reader of the files of a version, goes through it.
#[async_trait]
pub trait VersionReader: Send + Sync {
    /// `local` is the file of a zip version on this computer (in place or fetched to the
    /// staging area and verified); a deduplicated version ignores it and is read from the
    /// repository of a destination that holds it.
    async fn open(
        &self,
        version: &arka_domain::catalog::BackupVersion,
        local: Option<&Path>,
        ctx: &super::TransferContext,
    ) -> Result<Box<dyn ArchiveEntries>, ArchiveError>;
}

// --- Writing back --------------------------------------------------------------------------

/// What a database restore did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbRestoreStats {
    pub statements: u64,
    /// Bytes of SQL read.
    pub bytes: u64,
    /// Tables and views whose sections ran, in dump order.
    pub tables: Vec<String>,
    /// Removed definers and other remarks for the user.
    pub warnings: Vec<String>,
}

/// Whether a `CreateNew` restore created its database. The restorer marks it right after
/// its `CREATE DATABASE` (or equivalent) succeeds, and only then: a restore that finds the
/// name taken creates nothing and leaves it unmarked. Only a database marked here may be
/// dropped when the restore fails (SDD §10.7, `Cleanup`).
#[derive(Debug, Default)]
pub struct DatabaseCreation(AtomicBool);

impl DatabaseCreation {
    /// The database now exists because this restore created it.
    pub fn mark_created(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    #[must_use]
    pub fn created(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// The flag itself, for the engines (which do not know this type).
    #[must_use]
    pub fn flag(&self) -> &AtomicBool {
        &self.0
    }
}

/// Restores dumps into a database engine (MySQL / MariaDB in the MVP).
#[async_trait]
pub trait DatabaseRestorer: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    async fn database_exists(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError>;
    /// [`Self::restore_tracked`] for callers that do not need to know whether the database
    /// was created.
    async fn restore(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        mode: &DbRestoreMode,
        tables: &TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<DbRestoreStats, ConnectorError> {
        let created = DatabaseCreation::default();
        self.restore_tracked(conn, db, mode, tables, sql, ctx, &created)
            .await
    }
    /// Executes the dump read from `sql` (`CreateNew` creates the database first, and never
    /// over an existing one). Reports SQL bytes read and statements executed, and honours
    /// the cancellation. `created` is marked once the database of a `CreateNew` has been
    /// created by this call, also when the restore then fails.
    #[allow(clippy::too_many_arguments)]
    async fn restore_tracked(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        mode: &DbRestoreMode,
        tables: &TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError>;
    /// Exact rows of each base table (validation).
    async fn count_rows(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError>;
    /// Only to undo a `CreateNew` that Arka itself created.
    async fn drop_database(&self, conn: &ResolvedAccess, db: &DbName)
    -> Result<(), ConnectorError>;
}

/// What exists at a path of the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RemoteStat {
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<Timestamp>,
}

/// Writes restored files (SFTP and this computer). Every write is atomic: nothing is visible
/// with the final name until it is complete, and a failed or cancelled write leaves nothing.
#[async_trait]
pub trait FileWriter: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    /// Creates `dir` if needed and checks that files can be written in it.
    async fn check_writable(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), ConnectorError>;
    async fn exists(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError>;
    async fn create_dir_all(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError>;
    /// Writes `data` to `path` (its folder exists), restoring the date and permissions of
    /// `meta`. Returns the bytes written; reports them through `ctx`.
    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError>;
    /// The relative path to write instead of `relative`, when where this writes cannot hold
    /// that name (Windows and `a:b`). `None`: it is written as it is. Two different paths
    /// never get the same one.
    fn renamed(&self, _conn: &ResolvedAccess, _relative: &str) -> Option<String> {
        None
    }
}

/// Resolves the restorer or writer of an access kind (OCP, like `ConnectorRegistry`).
#[derive(Clone, Default)]
pub struct RestoreRegistry {
    restorers: Vec<Arc<dyn DatabaseRestorer>>,
    writers: Vec<Arc<dyn FileWriter>>,
}

impl RestoreRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_restorer(mut self, restorer: Arc<dyn DatabaseRestorer>) -> Self {
        self.restorers.push(restorer);
        self
    }

    #[must_use]
    pub fn with_writer(mut self, writer: Arc<dyn FileWriter>) -> Self {
        self.writers.push(writer);
        self
    }

    pub fn restorer(&self, kind: AccessKind) -> Result<Arc<dyn DatabaseRestorer>, ConnectorError> {
        self.restorers
            .iter()
            .find(|r| r.supports(kind))
            .cloned()
            .ok_or_else(|| unsupported("database restore", kind))
    }

    pub fn writer(&self, kind: AccessKind) -> Result<Arc<dyn FileWriter>, ConnectorError> {
        self.writers
            .iter()
            .find(|w| w.supports(kind))
            .cloned()
            .ok_or_else(|| unsupported("file restore", kind))
    }
}

fn unsupported(what: &str, kind: AccessKind) -> ConnectorError {
    ConnectorError::new(
        ConnectorErrorKind::Unsupported,
        format!("no {what} connector for {kind}"),
    )
}

impl std::fmt::Debug for RestoreRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RestoreRegistry")
            .field("restorers", &self.restorers.len())
            .field("writers", &self.writers.len())
            .finish()
    }
}

// --- Jobs ------------------------------------------------------------------------------------

/// Write side of the restore jobs (`restores` + `restore_items`). `save` stores the pending
/// events in the outbox in the same transaction (last write wins: only the pipeline and
/// `CancelRestore` mutate a job).
#[async_trait]
pub trait RestoreRepository: Send + Sync {
    async fn get(&self, id: RestoreId) -> Result<Option<RestoreJob>, RepoError>;
    /// `Queued` and `Running` jobs (start-up recovery, "Restaurando" lines).
    async fn list_active(&self) -> Result<Vec<RestoreJob>, RepoError>;
    async fn save(&self, job: &mut RestoreJob) -> Result<(), RepoError>;
}

/// Read model of the restore history (`rm_restores`).
#[async_trait]
pub trait RestoreReader: Send + Sync {
    /// Newest first, optionally of one server. Returns the page and the total.
    async fn list(
        &self,
        server: Option<ServerId>,
        page: PageRequest,
    ) -> Result<(Vec<RestoreSummaryDto>, u64), RepoError>;
    async fn get(&self, id: RestoreId) -> Result<Option<RestoreSummaryDto>, RepoError>;
}

// --- Runtime ---------------------------------------------------------------------------------

/// Runs restore jobs (the `RunExecutor` of the app: same task set and server semaphores).
pub trait RestoreExecutor: Send + Sync {
    /// Spawns a `Queued` job.
    fn submit(&self, restore: RestoreId) -> Result<(), AppError>;
    /// Trips the cancellation token of a job the executor knows. `false` otherwise.
    fn cancel(&self, restore: RestoreId) -> bool;
}

/// A slot of a server (released when dropped).
pub struct ServerSlot(#[allow(dead_code)] Box<dyn Any + Send>);

impl ServerSlot {
    pub fn new(permit: impl Any + Send) -> Self {
        Self(Box::new(permit))
    }
}

impl std::fmt::Debug for ServerSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ServerSlot")
    }
}

/// The per-server and global limits shared with the backups: a restore never writes to a
/// server while a backup of that server runs.
#[async_trait]
pub trait ServerSlots: Send + Sync {
    /// Waits for a slot of `server` (the caller races it against its cancellation).
    async fn acquire(&self, server: ServerId) -> ServerSlot;
}

/// Starts a manual backup of a plan (the safety backup). `AlreadyRunning` when the plan has
/// one in progress (the restore then waits for that one).
#[async_trait]
pub trait BackupLauncher: Send + Sync {
    async fn launch(&self, plan: PlanId) -> Result<RunId, AppError>;
}
