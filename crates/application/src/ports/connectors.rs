//! Connector ports (SDD §11.1): databases, file trees, health and access tests.
//!
//! Rules for every adapter:
//! - Respect the [`CancellationToken`] at safe points (between tables, every few MB, between
//!   files) and return [`ConnectorErrorKind::Cancelled`].
//! - Classify errors with [`ConnectorErrorKind`] (transient: network, timeout, lock).
//! - Over SSH, refuse an unknown or changed host key (`HostKeyUnknown` / `HostKeyMismatch`);
//!   only [`AccessTester`] reports the presented key so the user can trust it (TOFU).
//! - Never log secrets: they are only reachable through [`ResolvedAccess::secret`].

use std::sync::Arc;
use std::time::Duration;

use arka_domain::inventory::{
    Access, AccessKind, Host, HostKeyFingerprint, SecretRef, Server, ServerHealth, SshAuth,
};
use arka_domain::shared::{ByteSize, ServerId};
use arka_domain::tasks::{DbName, FileSelectionOptions, Glob, RemotePath, TableSelection};
use arka_time::Timestamp;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite};
use futures::stream::BoxStream;
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

use super::{ConnectorError, ConnectorErrorKind};
use crate::dto::{DbEngine, EntryKind, TableKind};

/// An access of a server with its secrets fetched from the keychain, ready to connect.
#[derive(Debug, Clone)]
pub struct ResolvedAccess {
    pub server_id: ServerId,
    pub host: Host,
    pub access: Access,
    pub connect_timeout: Duration,
    secrets: Vec<(SecretRef, SecretString)>,
    /// A database inside a container of this Docker access (RF-33), with its password among
    /// the secrets.
    container: Option<arka_domain::tasks::DbContainer>,
    /// The snapshot of the local volume this run reads from (SDD §11.7). Weak: the run's
    /// [`crate::daily::ports::SnapshotGuard`] decides how long it lives.
    snapshot: Option<std::sync::Weak<dyn crate::daily::ports::SnapshotView>>,
    /// The SQLite database file a dump or a restore of this `Local` / `Sftp` access reads or
    /// writes (where it is now: a removable volume is resolved by the caller).
    sqlite_file: Option<RemotePath>,
}

impl ResolvedAccess {
    #[must_use]
    pub fn new(
        server_id: ServerId,
        host: Host,
        access: Access,
        connect_timeout: Duration,
        secrets: Vec<(SecretRef, SecretString)>,
    ) -> Self {
        Self {
            server_id,
            host,
            access,
            connect_timeout,
            secrets,
            container: None,
            snapshot: None,
            sqlite_file: None,
        }
    }

    /// Local reads of this access go through the snapshot of `guard` while it lives.
    #[must_use]
    pub fn reading_through(mut self, guard: &crate::daily::ports::SnapshotGuard) -> Self {
        self.snapshot = Some(Arc::downgrade(&guard.0));
        self
    }

    /// Where a local adapter reads `native` from: inside the snapshot of this run, if it has
    /// one alive that covers the path; `None` reads the path itself.
    #[must_use]
    pub fn snapshot_read_path(&self, native: &str) -> Option<String> {
        self.snapshot
            .as_ref()
            .and_then(std::sync::Weak::upgrade)
            .and_then(|view| view.read_path(native))
    }

    /// The SQLite database file a dump or a restore of this access reaches.
    #[must_use]
    pub fn with_sqlite_file(mut self, path: RemotePath) -> Self {
        self.sqlite_file = Some(path);
        self
    }

    /// The SQLite database file, if any.
    #[must_use]
    pub const fn sqlite_file(&self) -> Option<&RemotePath> {
        self.sqlite_file.as_ref()
    }

    /// The database container a dump or a restore of this Docker access reaches, with the
    /// password of its login (from the keychain, or typed in a test).
    #[must_use]
    pub fn with_container(
        mut self,
        container: arka_domain::tasks::DbContainer,
        password: SecretString,
    ) -> Self {
        self.secrets.retain(|(r, _)| r != container.secret());
        self.secrets.push((container.secret().clone(), password));
        self.container = Some(container);
        self
    }

    /// The database container (RF-33), if any.
    #[must_use]
    pub const fn container(&self) -> Option<&arka_domain::tasks::DbContainer> {
        self.container.as_ref()
    }

    #[must_use]
    pub const fn kind(&self) -> AccessKind {
        self.access.kind()
    }

    /// The same server and secrets reached through another access built from this one (the
    /// SSH login of a Docker access read as SFTP, RF-58).
    #[must_use]
    pub fn with_access(mut self, access: Access) -> Self {
        self.access = access;
        self
    }

    /// The files access of a Docker access: its SSH login as SFTP, or this Mac. `None` for
    /// any other access (or the SFTP credentials not yet resolved).
    #[must_use]
    pub fn docker_files_access(&self) -> Option<Access> {
        match &self.access {
            Access::Docker {
                transport:
                    arka_domain::inventory::DockerTransport::Ssh {
                        port,
                        user,
                        auth,
                        host_key,
                        ..
                    },
                ..
            } => Some(Access::Sftp {
                port: *port,
                user: user.clone(),
                auth: auth.clone(),
                host_key: host_key.clone(),
                jump: None,
            }),
            Access::Docker {
                transport: arka_domain::inventory::DockerTransport::Local { .. },
                ..
            } => Some(Access::local()),
            _ => None,
        }
    }

    /// The secret behind a reference of [`Self::access`] (password, key passphrase…).
    #[must_use]
    pub fn secret(&self, reference: &SecretRef) -> Option<&SecretString> {
        self.secrets
            .iter()
            .find(|(r, _)| r == reference)
            .map(|(_, s)| s)
    }
}

/// Every secret reference used by an access (including its SSH tunnel).
#[must_use]
pub fn secret_refs(access: &Access) -> Vec<SecretRef> {
    fn ssh(auth: &SshAuth, out: &mut Vec<SecretRef>) {
        match auth {
            SshAuth::Password(r) => out.push(r.clone()),
            SshAuth::PrivateKey {
                passphrase: Some(r),
                ..
            } => out.push(r.clone()),
            SshAuth::PrivateKey { .. } => {}
        }
    }
    let mut out = Vec::new();
    match access {
        Access::MySql { secret, tunnel, .. }
        | Access::Postgres { secret, tunnel, .. }
        | Access::Mongo { secret, tunnel, .. } => {
            out.push(secret.clone());
            // A tunnel with the SFTP credentials is resolved (`Server::effective_access`) into
            // its own login before it gets here.
            if let Some(arka_domain::inventory::TunnelLogin::Own(login)) = tunnel
                .as_ref()
                .map(arka_domain::inventory::SshTunnel::login)
            {
                ssh(&login.auth, &mut out);
            }
        }
        Access::Redis { secret, copy, .. } => {
            out.extend(secret.iter().cloned());
            if let arka_domain::inventory::RedisCopy::Ssh { auth, .. } = copy {
                ssh(auth, &mut out);
            }
        }
        Access::Sftp { auth, jump, .. } => {
            ssh(auth, &mut out);
            // The bastion has its own login (`jump-password` / `jump-passphrase`).
            if let Some(endpoint) = jump
                .as_ref()
                .and_then(arka_domain::inventory::SftpJump::endpoint)
            {
                ssh(endpoint.auth, &mut out);
            }
        }
        Access::Ftp { secret, .. } => out.push(secret.clone()),
        Access::Docker {
            transport: arka_domain::inventory::DockerTransport::Ssh { auth, .. },
            ..
        } => ssh(auth, &mut out),
        // `SftpCredentials` uses the secrets of the SFTP access (resolved through
        // `Server::effective_access`); this Mac needs none.
        Access::Docker { .. } | Access::Local { .. } => {}
    }
    out
}

/// Cumulative progress of one connector operation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transfer {
    pub bytes: u64,
    pub items: u64,
    pub current_item: Option<String>,
}

type ProgressFn = Arc<dyn Fn(Transfer) + Send + Sync>;

/// Cancellation and progress reporting handed to long operations, and the bandwidth limit
/// that applies to them (SDD §10.17).
#[derive(Clone)]
pub struct TransferContext {
    pub cancel: CancellationToken,
    progress: ProgressFn,
    throttle: Option<Arc<dyn super::bandwidth::Throttle>>,
    trace: Arc<super::bandwidth::BandwidthTrace>,
}

impl TransferContext {
    pub fn new(
        cancel: CancellationToken,
        progress: impl Fn(Transfer) + Send + Sync + 'static,
    ) -> Self {
        Self {
            cancel,
            progress: Arc::new(progress),
            throttle: None,
            trace: Arc::default(),
        }
    }

    /// Without progress reporting.
    #[must_use]
    pub fn detached(cancel: CancellationToken) -> Self {
        Self::new(cancel, |_| {})
    }

    /// The same operation (cancellation, throttle and trace) with another progress report
    /// (an item of a bigger operation, offsets…).
    #[must_use]
    pub fn with_progress(&self, progress: impl Fn(Transfer) + Send + Sync + 'static) -> Self {
        Self {
            cancel: self.cancel.clone(),
            progress: Arc::new(progress),
            throttle: self.throttle.clone(),
            trace: self.trace.clone(),
        }
    }

    /// Shares `trace` (the caller reads it to know whether a limit slowed the operation and
    /// which one is in force).
    #[must_use]
    pub fn with_trace(mut self, trace: Arc<super::bandwidth::BandwidthTrace>) -> Self {
        self.trace = trace;
        self
    }

    /// Adds a throttle (both apply when it already had one).
    #[must_use]
    pub fn with_throttle(&self, throttle: Option<Arc<dyn super::bandwidth::Throttle>>) -> Self {
        let mut out = self.clone();
        out.throttle = match (self.throttle.clone(), throttle) {
            (Some(first), Some(second)) => Some(Arc::new(super::bandwidth::ChainedThrottle {
                first,
                second,
            })),
            (a, b) => a.or(b),
        };
        out
    }

    /// The throttle of the operation, if any.
    #[must_use]
    pub fn throttle(&self) -> Option<&Arc<dyn super::bandwidth::Throttle>> {
        self.throttle.as_ref()
    }

    /// What the throttles of the operation did.
    #[must_use]
    pub fn trace(&self) -> &Arc<super::bandwidth::BandwidthTrace> {
        &self.trace
    }

    /// Waits for the tokens of `bytes` (adapters call it for every chunk they move). Without
    /// a throttle it returns at once.
    pub async fn pace(&self, bytes: u64) {
        if let Some(throttle) = &self.throttle {
            let waited = throttle.acquire(bytes).await;
            self.trace.record(throttle.limit_bps(), waited);
        }
    }

    /// Reports the cumulative progress of the operation (cheap; call it often).
    pub fn report(&self, transfer: Transfer) {
        (self.progress)(transfer);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    /// `Err(Cancelled)` once the token is cancelled.
    pub fn check(&self) -> Result<(), ConnectorError> {
        if self.is_cancelled() {
            Err(ConnectorError::cancelled())
        } else {
            Ok(())
        }
    }
}

impl std::fmt::Debug for TransferContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransferContext")
            .field("cancelled", &self.cancel.is_cancelled())
            .finish_non_exhaustive()
    }
}

// --- Databases -----------------------------------------------------------------------------

/// A database visible through an access (`BrowseSource`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseInfo {
    pub name: String,
    pub size: Option<ByteSize>,
    pub tables: Option<u32>,
}

/// A table of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableInfo {
    pub name: String,
    pub kind: TableKind,
    pub rows: Option<u64>,
    pub size: ByteSize,
}

/// Structure of a database (`information_schema`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbCatalog {
    pub engine: DbEngine,
    pub server_version: String,
    pub tables: Vec<TableInfo>,
}

/// What a dump wrote for one table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDumpStats {
    pub name: String,
    pub rows: u64,
    /// Bytes of SQL written for the table (DDL + data).
    pub bytes: u64,
    /// What the index of the version keeps about the table (SDD §12.3); connectors that do
    /// not know it leave the default.
    pub detail: TableDumpDetail,
}

/// Details of a dumped table for the index of the version (`db_tables`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableDumpDetail {
    pub schema: Option<String>,
    pub engine: Option<String>,
    pub collation: Option<String>,
    /// `DATA_LENGTH` / `INDEX_LENGTH` of `information_schema`.
    pub data_bytes: Option<u64>,
    pub index_bytes: Option<u64>,
    /// SHA-256 (hex) of the section of the table in the dump.
    pub sha256: Option<String>,
    /// `CREATE TABLE …` as dumped.
    pub create_sql: Option<String>,
}

/// A view, routine, trigger or event written by a dump (`db_objects` of the index).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DbObjectStats {
    /// `view`, `procedure`, `function`, `trigger` or `event`.
    pub kind: String,
    pub name: String,
    /// SHA-256 (hex) of the definition as dumped.
    pub definition_sha256: Option<String>,
    pub definer: Option<String>,
}

/// Result of a dump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpStats {
    pub engine: DbEngine,
    pub server_version: String,
    pub tables: u32,
    pub rows: u64,
    /// Bytes of SQL written.
    pub bytes: u64,
    /// Per-table statistics, in dump order (empty if the connector does not report them).
    pub per_table: Vec<TableDumpStats>,
    /// Views, routines, triggers and events (empty if the connector does not report them).
    pub objects: Vec<DbObjectStats>,
    /// Remarks for the log and the warnings of the version (e.g. a SQLite copy downloaded
    /// while the database could be written).
    pub warnings: Vec<DumpWarning>,
}

/// A remark of a dump: it makes the version "con avisos".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpWarning {
    pub code: String,
    pub message: String,
}

#[async_trait]
pub trait DatabaseDumper: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    async fn list_databases(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError>;
    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<DbCatalog, ConnectorError>;
    /// Estimated size of the dump (Preparing).
    async fn estimate(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError>;
    /// The name of the dump in the staging and in the version (`db/<name>`): `<db>.sql` for
    /// SQL dumps, `<db>.archive.gz` for MongoDB, `dump.rdb` for Redis and `<db>.sqlite` for
    /// the consistent copy of a SQLite database.
    fn dump_file_name(&self, db: &DbName) -> String {
        format!("{db}.sql")
    }
    /// Consistent dump to `out` (SDD §11.3). Reports bytes written and tables done.
    async fn dump(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError>;
}

// --- Files ---------------------------------------------------------------------------------

/// Filters of a file source.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileFilter {
    /// Empty = everything. Applied to the path relative to the root.
    pub include: Vec<Glob>,
    /// Excluded files and directories (a matching directory is not descended).
    pub exclude: Vec<Glob>,
    pub follow_symlinks: bool,
    /// The ignore files of the source that apply (`.arkaignore`, `.gitignore`, SDD §6.3.2).
    pub ignore: FileSelectionOptions,
}

/// An ignore file found while listing (`.arkaignore` or `.gitignore`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreFileReport {
    /// Relative to the listed root (`.arkaignore`, `web/.arkaignore`).
    pub path: String,
    /// SHA-256 (lowercase hex) of its bytes, when they were read.
    pub sha256: Option<String>,
    pub bytes: u64,
    /// The rules that apply, as written (comments, blank and invalid lines left out).
    pub rules: Vec<String>,
}

/// An entry an ignore file excluded, with the rule that did it (`git check-ignore -v`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoredEntry {
    /// Relative to the listed root.
    pub path: String,
    pub is_dir: bool,
    /// Bytes of a file (0 for a folder: it is not descended).
    pub size: u64,
    /// The ignore file (relative to the root), the line and the rule.
    pub file: String,
    pub line: u32,
    pub pattern: String,
}

/// A problem of an ignore file. Never fatal: the rule or the file is skipped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IgnoreWarning {
    /// `IgnoreFileSkipped` (too large or unreadable) or `IgnoreRuleInvalid`.
    pub code: &'static str,
    /// The ignore file, relative to the root.
    pub file: String,
    pub line: Option<u32>,
    /// In Spanish, for the log of the version.
    pub message: String,
}

/// What the ignore files did during a listing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IgnoreReport {
    pub files: Vec<IgnoreFileReport>,
    /// Files the task would have copied and an ignore file excluded (the ones inside an
    /// excluded folder are not counted: it is not descended).
    pub ignored_files: u64,
    pub ignored_bytes: u64,
    /// Folders excluded (not descended).
    pub ignored_dirs: u64,
    /// The excluded entries of the first levels ([`IgnoreReport::EXPLAINED_DEPTH`]), at most
    /// [`IgnoreReport::EXPLAINED_MAX`], in listing order.
    pub excluded: Vec<IgnoredEntry>,
    pub warnings: Vec<IgnoreWarning>,
}

impl IgnoreReport {
    /// Levels below the root whose excluded entries are explained.
    pub const EXPLAINED_DEPTH: usize = 3;
    /// Explained entries at most.
    pub const EXPLAINED_MAX: usize = 200;
}

/// A recursive listing: its entries and what the ignore files did. The report is complete
/// when `list` returns (the connectors walk the tree before streaming the entries).
pub struct FileListing {
    pub entries: EntryStream,
    pub ignore: IgnoreReport,
}

impl FileListing {
    /// A listing without ignore files.
    #[must_use]
    pub fn new(entries: EntryStream) -> Self {
        Self {
            entries,
            ignore: IgnoreReport::default(),
        }
    }
}

impl std::fmt::Debug for FileListing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileListing")
            .field("ignore", &self.ignore)
            .finish_non_exhaustive()
    }
}

/// An entry of a remote (or local) tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteEntry {
    /// Absolute path on the server.
    pub path: String,
    /// `/`-separated path relative to the listed root (no leading `/`).
    pub relative: String,
    pub kind: EntryKind,
    pub size: u64,
    pub modified: Option<Timestamp>,
    /// Unix permissions, when `preserve_metadata`.
    pub mode: Option<u32>,
    /// The rest of the metadata the source gives (index of the version, SDD §12.3).
    pub stat: FileStat,
}

/// Metadata of an entry beyond size, `mtime` and mode. `None` where the source does not
/// give it: SFTP v3 has `atime`, owner and group but no `ctime` nor creation time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileStat {
    pub accessed: Option<Timestamp>,
    /// Change of the inode (`ctime`).
    pub changed: Option<Timestamp>,
    /// Creation (`btime`: macOS, Windows and some Linux file systems).
    pub created: Option<Timestamp>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub owner: Option<String>,
    pub group: Option<String>,
    /// Target of a symbolic link.
    pub symlink_target: Option<String>,
    /// Unix permissions as the source reports them (also without `preserve_metadata`).
    pub mode: Option<u32>,
    /// Inode and device of a local file on Unix (change detection of the incremental copies,
    /// ADR-013); `None` elsewhere.
    pub inode: Option<u64>,
    pub device: Option<u64>,
}

/// Stream of entries of a listing.
pub type EntryStream = BoxStream<'static, Result<RemoteEntry, ConnectorError>>;

/// What a recursive listing has found so far (Preparing, SDD §10.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ListingProgress {
    /// Folders read.
    pub dirs: u64,
    /// Files listed (after the filters).
    pub files: u64,
    /// Bytes of those files.
    pub bytes: u64,
    /// The folder being read.
    pub current_dir: String,
}

/// Receives the progress of a listing while it walks the tree (at most every 100 ms, and
/// once more with the totals).
pub trait ListingObserver: Send + Sync {
    fn listed(&self, progress: &ListingProgress);
}

#[async_trait]
pub trait FileSource: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    /// Opportunistically reads complete files from a bounded batch. Missing keys are
    /// streamed normally, including files that grew beyond the connector's buffer limit.
    async fn prefetch(
        &self,
        _conn: &ResolvedAccess,
        _files: &[RemoteEntry],
        _cancel: &CancellationToken,
    ) -> Result<std::collections::HashMap<String, Vec<u8>>, ConnectorError> {
        Ok(Default::default())
    }
    /// Recursive listing of `root` with the filters: files and the directories that contain
    /// them, depth first. A path the listing could not read (a folder without permission, an
    /// entry that vanished, a name that is not UTF-8) is an `Err` item of kind
    /// `PermissionDenied`, `NotFound` or `InvalidInput` and the stream goes on: the pipeline
    /// counts it as a warning of the version. Any other `Err` item is fatal.
    ///
    /// With `filter.ignore`, the ignore files of each folder are read before its entries
    /// (SDD §6.3.2): an entry they exclude is not listed and an excluded folder is not
    /// descended; [`FileListing::ignore`] says what they did. A `!` never re-includes what
    /// the globs of the task exclude.
    async fn list(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError>;
    /// Like [`list`](Self::list), telling `observer` what it has found while it walks (the
    /// listing of a large tree over the internet takes minutes). A source that cannot report
    /// lists without telling anything.
    async fn list_observed(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Arc<dyn ListingObserver>,
    ) -> Result<FileListing, ConnectorError> {
        let _ = observer;
        self.list(conn, root, filter, cancel).await
    }
    /// One level of a directory (`BrowseSource`).
    async fn read_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError>;
    /// Opens a file for streaming. A file that no longer exists → `NotFound`.
    async fn open(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError>;
}

// --- Health and access tests ---------------------------------------------------------------

/// Result of a health probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HealthReport {
    pub health: ServerHealth,
    pub latency_ms: Option<u32>,
}

#[async_trait]
pub trait HealthProbe: Send + Sync {
    async fn probe(&self, server: &Server) -> HealthReport;
}

/// Result of a successful access test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccessTestReport {
    pub latency_ms: u32,
    pub server_version: Option<String>,
    /// The key the server presented: SSH host key (SFTP, Docker, tunnels) or TLS certificate
    /// (FTPS, databases).
    pub host_key: Option<HostKeyFingerprint>,
    /// Whether the test logged in. `false`: the key was never confirmed, so the test stopped
    /// right after the key exchange (or the TLS handshake) without sending any credential
    /// (TOFU, SDD §16); it is repeated once the user trusts `host_key`.
    pub authenticated: bool,
    /// The key is the bastion of an SFTP jump (not the target itself).
    pub jump: bool,
}

impl AccessTestReport {
    /// A test that logged in.
    #[must_use]
    pub const fn authenticated(
        latency_ms: u32,
        server_version: Option<String>,
        host_key: Option<HostKeyFingerprint>,
    ) -> Self {
        Self {
            latency_ms,
            server_version,
            host_key,
            authenticated: true,
            jump: false,
        }
    }

    /// A test that stopped before logging in: `host_key` must be confirmed first.
    #[must_use]
    pub const fn unconfirmed(latency_ms: u32, host_key: HostKeyFingerprint) -> Self {
        Self {
            latency_ms,
            server_version: None,
            host_key: Some(host_key),
            authenticated: false,
            jump: false,
        }
    }

    /// A test that stopped on the bastion of an SFTP jump before reaching the target.
    #[must_use]
    pub const fn unconfirmed_jump(latency_ms: u32, host_key: HostKeyFingerprint) -> Self {
        Self {
            latency_ms,
            server_version: None,
            host_key: Some(host_key),
            authenticated: false,
            jump: true,
        }
    }

    /// The outcome of a test: a key never confirmed is not a failure, it is a report that
    /// did not log in (the user confirms the key and the test runs again).
    pub fn settle(result: Result<Self, ConnectorError>) -> Result<Self, ConnectorError> {
        match result {
            Err(ConnectorError {
                kind: ConnectorErrorKind::HostKeyUnknown,
                presented_key: Some(key),
                ..
            }) => Ok(Self::unconfirmed(0, key)),
            other => other,
        }
    }
}

#[async_trait]
pub trait AccessTester: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    /// Connects and authenticates. Unlike the other connectors, an unknown host key (or TLS
    /// certificate) is not an error: the test stops **before** sending any credential and
    /// returns it for the user to confirm ([`AccessTestReport::unconfirmed`]). A changed one
    /// is `HostKeyMismatch`.
    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError>;

    /// Opens only the SSH tunnel of a database access ("Probar SSH"): its latency and host key
    /// (an unknown one is returned, like `test`). Protocols without a tunnel do not support it.
    async fn test_tunnel(
        &self,
        _conn: &ResolvedAccess,
    ) -> Result<AccessTestReport, ConnectorError> {
        Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            "this access has no SSH tunnel",
        ))
    }
}

// --- Docker volumes (RF-58) ------------------------------------------------------------------

/// A container that mounts a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeUserInfo {
    /// 64 hex.
    pub id: String,
    pub name: String,
    /// `running`, `paused`, `exited`…
    pub state: String,
}

impl VolumeUserInfo {
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.state == "running"
    }
}

/// A volume of the Docker engine of a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DockerVolumeInfo {
    pub name: String,
    pub driver: String,
    /// Where its files are on the server.
    pub mountpoint: String,
    /// The containers that mount it.
    pub users: Vec<VolumeUserInfo>,
}

/// The volumes of a Docker access: listed and located through the read-only allowlist
/// (`GET /volumes`, `/volumes/{name}`), paused and resumed through the actions one
/// (`POST /containers/{id}/pause|unpause`). Over SSH, only to a trusted host key.
#[async_trait]
pub trait DockerVolumes: Send + Sync {
    async fn list(&self, conn: &ResolvedAccess) -> Result<Vec<DockerVolumeInfo>, ConnectorError>;
    /// One volume with its real mount point and its users. Missing → `NotFound`.
    async fn locate(
        &self,
        conn: &ResolvedAccess,
        name: &str,
    ) -> Result<DockerVolumeInfo, ConnectorError>;
    /// `docker pause` (`true`) or `docker unpause` (`false`).
    async fn set_paused(
        &self,
        conn: &ResolvedAccess,
        container_id: &str,
        paused: bool,
    ) -> Result<(), ConnectorError>;
}

// --- Registry ------------------------------------------------------------------------------

/// Resolves the connector of an access kind (OCP: new protocols are registered, no `match`).
#[derive(Clone, Default)]
pub struct ConnectorRegistry {
    dumpers: Vec<Arc<dyn DatabaseDumper>>,
    file_sources: Vec<Arc<dyn FileSource>>,
    testers: Vec<Arc<dyn AccessTester>>,
    docker_volumes: Option<Arc<dyn DockerVolumes>>,
}

impl ConnectorRegistry {
    /// The volumes of Docker accesses (RF-58).
    #[must_use]
    pub fn with_docker_volumes(mut self, volumes: Arc<dyn DockerVolumes>) -> Self {
        self.docker_volumes = Some(volumes);
        self
    }

    pub fn docker_volumes(&self) -> Result<Arc<dyn DockerVolumes>, ConnectorError> {
        self.docker_volumes
            .clone()
            .ok_or_else(|| unsupported("docker volumes", AccessKind::Docker))
    }

    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with_dumper(mut self, dumper: Arc<dyn DatabaseDumper>) -> Self {
        self.dumpers.push(dumper);
        self
    }

    #[must_use]
    pub fn with_file_source(mut self, source: Arc<dyn FileSource>) -> Self {
        self.file_sources.push(source);
        self
    }

    #[must_use]
    pub fn with_tester(mut self, tester: Arc<dyn AccessTester>) -> Self {
        self.testers.push(tester);
        self
    }

    pub fn dumper(&self, kind: AccessKind) -> Result<Arc<dyn DatabaseDumper>, ConnectorError> {
        self.dumpers
            .iter()
            .find(|d| d.supports(kind))
            .cloned()
            .ok_or_else(|| unsupported("database", kind))
    }

    pub fn file_source(&self, kind: AccessKind) -> Result<Arc<dyn FileSource>, ConnectorError> {
        self.file_sources
            .iter()
            .find(|d| d.supports(kind))
            .cloned()
            .ok_or_else(|| unsupported("files", kind))
    }

    pub fn tester(&self, kind: AccessKind) -> Result<Arc<dyn AccessTester>, ConnectorError> {
        self.testers
            .iter()
            .find(|d| d.supports(kind))
            .cloned()
            .ok_or_else(|| unsupported("test", kind))
    }
}

fn unsupported(what: &str, kind: AccessKind) -> ConnectorError {
    ConnectorError::new(
        ConnectorErrorKind::Unsupported,
        format!("no {what} connector for {kind}"),
    )
}

impl std::fmt::Debug for ConnectorRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConnectorRegistry")
            .field("dumpers", &self.dumpers.len())
            .field("file_sources", &self.file_sources.len())
            .field("testers", &self.testers.len())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use arka_domain::inventory::{Host, Port, SecretRef, SftpJump, SshAuth, Username};

    use super::*;

    #[test]
    fn the_secrets_of_an_sftp_bastion_are_resolved_too() {
        let access = Access::Sftp {
            port: Port::SSH,
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/s/sftp/password").unwrap()),
            host_key: None,
            jump: Some(SftpJump::new(
                Host::parse("bastion").unwrap(),
                Port::SSH,
                Username::new("jump").unwrap(),
                SshAuth::Password(SecretRef::new("arka/s/sftp/jump-password").unwrap()),
                None,
            )),
        };
        let refs: Vec<String> = secret_refs(&access)
            .iter()
            .map(|r| r.as_str().to_owned())
            .collect();
        assert_eq!(refs, ["arka/s/sftp/password", "arka/s/sftp/jump-password"]);
    }
}
