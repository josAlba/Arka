//! Ports of the server file explorer (SDD §11.6 `RemoteFs`, §14.12).
//!
//! - [`RemoteFs`]: browse and change files over SFTP, FTP/FTPS or this computer. Every write
//!   is atomic (temporary name → rename) and honours a [`Precondition`].
//! - [`TransferQueue`]: uploads, downloads and deletions in the background, 2 at a time per
//!   server (its own semaphore, never the backups' one), with progress and retries.
//! - [`LocalFileInspector`]: what the user dropped from the Finder / Explorer.
//! - [`ContentHasher`]: the SHA-256 of what the editor read (the stamp of a save).

use std::path::PathBuf;
use std::sync::Arc;

use arka_domain::inventory::AccessKind;
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::AsyncRead;

use super::dto::{ConflictChoiceDto, TransferDto};
use crate::error::AppError;
use crate::ports::{
    ConnectorError, ConnectorErrorKind, EntryMeta, RemoteEntry, RemoteStat, ResolvedAccess,
    TransferContext,
};

/// What `write_atomic` expects to find at the path before replacing it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Precondition {
    /// Write whatever is there ("Sobrescribir").
    Any,
    /// The path must not exist (a new file; an upload that must not replace anything).
    NotExists,
    /// The file must still be the one the editor read: same size and modification time and,
    /// when given, the same SHA-256 (hex). Otherwise `ConnectorErrorKind::Conflict`.
    Unchanged {
        size: u64,
        modified: Option<DateTime<Utc>>,
        sha256: Option<String>,
    },
}

/// Bytes `[offset, offset + length)` of a file (`length: None` = up to the end).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    pub offset: u64,
    pub length: Option<u64>,
}

/// What a removal deleted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RemoveStats {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
}

/// The explorer's view of a server: SFTP, FTP/FTPS and local folders (`Access::Local`).
///
/// Contract (the battery `infrastructure/tests/contract/remote_fs.rs` runs it on every
/// adapter):
/// - Paths are absolute and normalised ([`RemotePath`]); nothing is resolved relative to a
///   working folder.
/// - `list` returns one level (no `.` nor `..`), `relative` = the name.
/// - `stat` does not follow symbolic links; `None` when nothing is there.
/// - `write_atomic` writes to a temporary name in the same folder and renames it over the
///   final one only when complete; on error or cancellation nothing is left behind and the
///   old file is intact. The precondition is checked before writing and again right before
///   the rename (a conflict leaves the target untouched).
/// - `rename` never replaces an existing target unless `overwrite` (`Conflict` otherwise).
/// - `remove` of a folder needs `recursive`; it checks the cancellation between entries and
///   reports `items`/`bytes` through the context.
/// - Errors are classified like every connector (`NotFound`, `PermissionDenied`, transient
///   network errors…); a name that already exists is `Conflict`.
#[async_trait]
pub trait RemoteFs: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    /// The folder the session starts in (SFTP `realpath .`, FTP `PWD`, the user's home).
    async fn home(&self, conn: &ResolvedAccess) -> Result<RemotePath, ConnectorError>;
    async fn list(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError>;
    async fn stat(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError>;
    /// Streams a file (or a range of it). A folder is `InvalidInput`.
    async fn read(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        range: Option<ByteRange>,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError>;
    /// Writes `data` to `path` (its folder exists) atomically; returns what is there after.
    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        expect: Precondition,
        ctx: &TransferContext,
    ) -> Result<RemoteStat, ConnectorError>;
    /// One folder (its parent exists). An existing name is `Conflict`.
    async fn create_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError>;
    async fn rename(
        &self,
        conn: &ResolvedAccess,
        from: &RemotePath,
        to: &RemotePath,
        overwrite: bool,
    ) -> Result<(), ConnectorError>;
    async fn remove(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        recursive: bool,
        ctx: &TransferContext,
    ) -> Result<RemoveStats, ConnectorError>;
}

/// Resolves the [`RemoteFs`] of an access kind (OCP, like `ConnectorRegistry`).
#[derive(Clone, Default)]
pub struct RemoteFsRegistry {
    adapters: Vec<Arc<dyn RemoteFs>>,
}

impl RemoteFsRegistry {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn with(mut self, adapter: Arc<dyn RemoteFs>) -> Self {
        self.adapters.push(adapter);
        self
    }

    pub fn get(&self, kind: AccessKind) -> Result<Arc<dyn RemoteFs>, ConnectorError> {
        self.adapters
            .iter()
            .find(|a| a.supports(kind))
            .cloned()
            .ok_or_else(|| {
                ConnectorError::new(
                    ConnectorErrorKind::Unsupported,
                    format!("the file explorer cannot browse {kind}"),
                )
            })
    }
}

impl std::fmt::Debug for RemoteFsRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RemoteFsRegistry")
            .field("adapters", &self.adapters.len())
            .finish()
    }
}

/// A dropped file or folder of this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalItem {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    /// Total bytes (of every file inside a folder).
    pub size: u64,
    pub files: u64,
}

/// Looks at what the user dropped (sizes for the conflicts dialog and the queue).
#[async_trait]
pub trait LocalFileInspector: Send + Sync {
    /// `NotFound` if it does not exist. Symbolic links are not followed.
    async fn inspect(&self, path: &std::path::Path) -> Result<LocalItem, ConnectorError>;
}

/// SHA-256 (lowercase hex) of the bytes the editor read.
pub trait ContentHasher: Send + Sync {
    fn sha256(&self, bytes: &[u8]) -> String;
}

/// One file or folder to upload, with what to do if its name is taken.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UploadItem {
    pub local: PathBuf,
    /// Target path (`remote_dir/name`).
    pub target: RemotePath,
    pub conflict: ConflictChoiceDto,
}

/// A job of the queue. The connection is resolved once (secrets in memory only).
#[derive(Debug, Clone)]
pub enum TransferJob {
    Upload {
        conn: ResolvedAccess,
        item: UploadItem,
    },
    Download {
        conn: ResolvedAccess,
        source: RemotePath,
        /// A folder of this computer; an existing name gets " (1)", " (2)"…
        local_dir: PathBuf,
    },
    Delete {
        conn: ResolvedAccess,
        paths: Vec<RemotePath>,
    },
}

/// The background queue of the explorer (`files://transfers`).
pub trait TransferQueue: Send + Sync {
    /// Queues a job and returns its id. `server_name` is only for the list.
    fn enqueue(&self, server_name: &str, job: TransferJob) -> String;
    /// Every job still in the list (running first, then queued, then finished; newest first).
    fn list(&self) -> Vec<TransferDto>;
    /// Cancels a queued or running job. `false` if it is unknown or already finished.
    fn cancel(&self, id: &str) -> bool;
    /// Queues a failed or cancelled job again (it resumes where it stopped).
    fn retry(&self, id: &str) -> Result<(), AppError>;
    /// Forgets the finished jobs.
    fn clear_finished(&self);
}
