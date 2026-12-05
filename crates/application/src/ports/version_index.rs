//! The index of a version (`index.sqlite`, SDD §12.3): written by the pipeline next to the
//! zip and inside it, read by the report, the search, the comparison and the restore tree.
//!
//! - [`VersionIndexWriter`] creates the index of a version being built (in the staging area)
//!   and [`VersionIndexSink`] receives its rows in batches.
//! - [`VersionIndexReader`] answers questions about the index of a stored version: it reads
//!   the sidecar file (`<version>.index.sqlite`) and, if it is missing, extracts the copy of
//!   the zip (`.arka/index.sqlite`) and regenerates the sidecar. A version made before the
//!   index existed has none: every method answers `Ok(None)`.

use std::path::Path;

use arka_domain::catalog::RepositoryPath;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use thiserror::Error;

use super::PageRequest;

/// Entry of the zip that holds the index (always the last one).
pub const INDEX_ZIP_ENTRY: &str = ".arka/index.sqlite";

/// Name of the index file in the staging area.
pub const INDEX_STAGING_NAME: &str = "index.sqlite";

/// `PRAGMA user_version` of the indexes this version of Arka writes. Version 2 adds the
/// ignore files (`ignore_files`, `backup.ignored_*`, SDD §6.3.2); version 1 is still read.
pub const INDEX_FORMAT_VERSION: u32 = 2;

/// Name of the sidecar index of a version file: `2026-11-26_031500.zip` →
/// `2026-11-26_031500.index.sqlite`. In an encrypted destination the sidecar is encrypted as
/// well (`.index.sqlite.age`, SDD §16.1): `encrypted` is the hook for that phase.
#[must_use]
pub fn index_sidecar_name(version_file: &str, encrypted: bool) -> String {
    let stem = version_file
        .strip_suffix(".zip.age")
        .or_else(|| version_file.strip_suffix(".zip"))
        .unwrap_or(version_file);
    if encrypted {
        format!("{stem}.index.sqlite.age")
    } else {
        format!("{stem}.index.sqlite")
    }
}

/// Error of the index adapters.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum IndexError {
    /// The index file is damaged or is not an index of Arka.
    #[error("corrupt index: {0}")]
    Corrupt(String),
    /// Written by a newer Arka (`PRAGMA user_version` greater than ours).
    #[error("index format {0} is not supported")]
    UnsupportedFormat(u32),
    /// The version or its destination cannot be read from this computer.
    #[error("unavailable: {0}")]
    Unavailable(String),
    #[error("{0}")]
    Io(String),
}

// --- Rows -----------------------------------------------------------------------------------

/// Table `backup`: one row, the version itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexBackup {
    pub version_id: String,
    pub run_id: String,
    pub created_at: Option<DateTime<Utc>>,
    /// When the index was closed (end of the compression).
    pub finished_at: Option<DateTime<Utc>>,
    /// `database` or `files`.
    pub kind: String,
    /// `scheduled`, `manual`, `catch_up`…
    pub trigger: String,
    pub app_version: String,
    pub format_version: u32,
    /// `deflate:6`, `zstd:3`.
    pub compression: String,
    /// `None` = not encrypted (`age` once the destination encrypts, SDD §16.1).
    pub encryption: Option<String>,
    /// Bytes of the content (dump or files) before compressing.
    pub original_bytes: u64,
    /// Compressed bytes of the content entries (the zip without the index).
    pub stored_bytes: Option<u64>,
    /// SHA-256 of the content: the `.sql` of a dump; for files, of the sorted list
    /// `path\0sha256\n` of every stored file.
    pub sha256_of_content: Option<String>,
    pub warnings: u32,
    /// Files and bytes the ignore files of the source excluded, and folders not descended
    /// (0 in an index of format 1).
    pub ignored_files: u64,
    pub ignored_bytes: u64,
    pub ignored_dirs: u64,
}

/// Table `host`: the computer that made the copy.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexHost {
    pub name: String,
    pub os: String,
    pub os_version: Option<String>,
    pub model: Option<String>,
}

/// Table `server`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexServer {
    pub id: String,
    pub name: String,
    pub host: String,
    pub group_name: Option<String>,
    pub access_kind: String,
    pub server_version: Option<String>,
    pub latency_ms: Option<u32>,
}

/// Table `plan_snapshot`: the task as it was when the copy ran (JSON columns).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexPlan {
    pub id: String,
    pub name: String,
    pub source_json: String,
    pub schedule_json: Option<String>,
    pub retention_json: String,
    pub options_json: String,
}

/// Table `phases`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexPhase {
    pub phase: String,
    pub attempt: u8,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub bytes: u64,
    pub items: u64,
    /// `completed`, `failed`, `cancelled` or `None` (still running when the index closed).
    pub outcome: Option<String>,
}

/// What happened to a file of the source.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum IndexFileStatus {
    /// In the zip.
    Stored,
    /// Not copied on purpose (a symbolic link, a name a zip cannot hold, a path the listing
    /// could not read).
    Skipped,
    /// Gone between the listing and the copy.
    Vanished,
    /// No permission or locked.
    Unreadable,
    /// In the zip, but it changed while it was read (size differs from the listing).
    Changed,
}

impl IndexFileStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stored => "stored",
            Self::Skipped => "skipped",
            Self::Vanished => "vanished",
            Self::Unreadable => "unreadable",
            Self::Changed => "changed",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw {
            "stored" => Self::Stored,
            "skipped" => Self::Skipped,
            "vanished" => Self::Vanished,
            "unreadable" => Self::Unreadable,
            "changed" => Self::Changed,
            _ => return None,
        })
    }

    /// The file is inside the zip.
    #[must_use]
    pub const fn is_in_zip(self) -> bool {
        matches!(self, Self::Stored | Self::Changed)
    }
}

/// `file`, `dir` or `symlink`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IndexFileKind {
    File,
    Dir,
    Symlink,
}

impl IndexFileKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Dir => "dir",
            Self::Symlink => "symlink",
        }
    }

    #[must_use]
    pub fn parse(raw: &str) -> Self {
        match raw {
            "dir" => Self::Dir,
            "symlink" => Self::Symlink,
            _ => Self::File,
        }
    }
}

/// Table `files`: every entry of the source (and the `.sql` of a dump). Dates are what the
/// source gives: `None` where it does not (SFTP v3 has no `ctime` nor `btime`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexFile {
    /// Relative to the root of the source, `/`-separated (`src/app/a.php`, `shop.sql`).
    pub path: String,
    pub kind: IndexFileKind,
    pub size: u64,
    pub mode: Option<u32>,
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    pub owner: Option<String>,
    pub group_name: Option<String>,
    pub mtime: Option<DateTime<Utc>>,
    pub ctime: Option<DateTime<Utc>>,
    pub btime: Option<DateTime<Utc>>,
    pub atime: Option<DateTime<Utc>>,
    pub symlink_target: Option<String>,
    /// Lowercase hex, computed while the file was compressed.
    pub sha256: Option<String>,
    pub crc32: Option<u32>,
    /// Name of the entry in the zip (`files/src/app/a.php`).
    pub zip_entry: Option<String>,
    /// Compressed bytes of the entry.
    pub stored_size: Option<u64>,
    pub status: IndexFileStatus,
    pub note: Option<String>,
}

impl IndexFile {
    /// A file entry with nothing else known.
    #[must_use]
    pub fn new(path: impl Into<String>, kind: IndexFileKind, status: IndexFileStatus) -> Self {
        Self {
            path: path.into(),
            kind,
            size: 0,
            mode: None,
            uid: None,
            gid: None,
            owner: None,
            group_name: None,
            mtime: None,
            ctime: None,
            btime: None,
            atime: None,
            symlink_target: None,
            sha256: None,
            crc32: None,
            zip_entry: None,
            stored_size: None,
            status,
            note: None,
        }
    }
}

/// Table `db_tables`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexTable {
    pub schema: Option<String>,
    pub name: String,
    /// `table` or `view`.
    pub kind: String,
    pub engine: Option<String>,
    pub collation: Option<String>,
    pub rows: Option<u64>,
    pub data_bytes: Option<u64>,
    pub index_bytes: Option<u64>,
    pub dump_bytes: Option<u64>,
    /// SHA-256 of the section of the table in the `.sql`.
    pub dump_sha256: Option<String>,
    pub create_sql: Option<String>,
}

/// Table `db_objects`: views, routines, triggers and events.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexObject {
    /// `view`, `procedure`, `function`, `trigger` or `event`.
    pub kind: String,
    pub name: String,
    pub definition_sha256: Option<String>,
    pub definer: Option<String>,
}

/// Table `warnings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexWarning {
    pub at: DateTime<Utc>,
    /// `FileVanished`, `FileUnreadable`, `FileChanged`, `NameNotStorable`, `ListingSkipped`…
    pub code: String,
    pub path: Option<String>,
    pub message: String,
}

/// Table `ignore_files`: an ignore file applied to the copy (`.arkaignore`, `.gitignore`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexIgnoreFile {
    /// Relative to the root of the source.
    pub path: String,
    pub sha256: Option<String>,
    /// The rules that applied, one per line.
    pub rules: String,
}

/// Table `log`: the log of the run, summarised.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexLogLine {
    pub at: DateTime<Utc>,
    /// `info`, `warn` or `error`.
    pub level: String,
    pub message: String,
}

/// Everything but the rows streamed in batches, written when the index is closed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexMeta {
    pub backup: IndexBackup,
    pub host: IndexHost,
    pub server: IndexServer,
    pub plan: IndexPlan,
    pub phases: Vec<IndexPhase>,
    pub tables: Vec<IndexTable>,
    pub objects: Vec<IndexObject>,
    pub warnings: Vec<IndexWarning>,
    pub log: Vec<IndexLogLine>,
    pub ignore_files: Vec<IndexIgnoreFile>,
}

// --- Writing ----------------------------------------------------------------------------------

/// Creates the index of a version being built.
#[async_trait]
pub trait VersionIndexWriter: Send + Sync {
    /// Creates (truncates) an empty index at `path` (a file of the staging area).
    async fn create(&self, path: &Path) -> Result<Box<dyn VersionIndexSink>, IndexError>;
    /// Opens a finished index for reading (to add it to the zip).
    async fn open(
        &self,
        path: &Path,
    ) -> Result<Box<dyn futures::io::AsyncRead + Unpin + Send>, IndexError>;
}

/// An index being written. Dropping it without `finish` leaves an incomplete file in the
/// staging area (removed by `Cleanup`).
#[async_trait]
pub trait VersionIndexSink: Send {
    /// Appends rows of `files` (call it with batches of a few thousand).
    async fn add_files(&mut self, files: Vec<IndexFile>) -> Result<(), IndexError>;
    /// Completes the compressed size of rows already appended, once the archiver knows it
    /// (the entry is only closed when the next one starts). The pipeline appends rows while
    /// it compresses (issue #57), so this is what fills `files.stored_size`. The default
    /// implementation is a no-op for sinks that do not need it.
    async fn set_stored_sizes(&mut self, sizes: &[(String, u64)]) -> Result<(), IndexError> {
        let _ = sizes;
        Ok(())
    }
    /// Writes the remaining tables and closes the file. Returns its size in bytes.
    async fn finish(self: Box<Self>, meta: IndexMeta) -> Result<u64, IndexError>;
}

// --- Reading ----------------------------------------------------------------------------------

/// The whole index but the files, plus statistics of the tree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexReport {
    pub format_version: u32,
    pub meta: IndexMeta,
    pub tree: IndexTreeStats,
}

/// Counts of the `files` table.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexTreeStats {
    pub files: u64,
    pub directories: u64,
    pub symlinks: u64,
    /// Bytes of the files in the zip.
    pub bytes: u64,
    /// `(extension, files, bytes)` of the files in the zip, most bytes first (`""` = no
    /// extension).
    pub by_extension: Vec<(String, u64, u64)>,
    /// `(status, entries)`.
    pub by_status: Vec<(IndexFileStatus, u64)>,
    /// The largest files in the zip, largest first.
    pub largest: Vec<IndexFile>,
    /// Some entry has `ctime` / `btime` (SFTP has neither).
    pub has_ctime: bool,
    pub has_btime: bool,
}

/// One child of a folder of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDirEntry {
    pub name: String,
    /// Relative to the root of the version.
    pub path: String,
    pub is_dir: bool,
    /// Bytes of the files below (in the zip), or of the file.
    pub size: u64,
    /// Files below (in the zip); 1 for a file.
    pub files: u64,
    /// The entry itself, when it is in the index (a folder that only appears as the parent
    /// of its files has none).
    pub file: Option<IndexFile>,
}

/// Which files of a folder to list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirScope {
    /// Only what is inside the zip (the restore tree).
    InZip,
    /// Every entry, also vanished, unreadable and skipped ones (the report).
    All,
}

/// A pattern of the file search.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePattern {
    /// Case-insensitive substring of the path.
    Contains(String),
    /// A glob (`*` and `?` do not cross `/`, `**` does) over the whole relative path; a
    /// pattern without `/` is matched against the file name.
    Glob(String),
}

/// How a file differs between two versions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileChange {
    Added,
    Removed,
    Modified,
}

impl FileChange {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Added => "added",
            Self::Removed => "removed",
            Self::Modified => "modified",
        }
    }
}

/// One changed file (`a` = the older side).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub path: String,
    pub change: FileChange,
    pub size_a: Option<u64>,
    pub size_b: Option<u64>,
    pub sha256_a: Option<String>,
    pub sha256_b: Option<String>,
    pub mtime_a: Option<DateTime<Utc>>,
    pub mtime_b: Option<DateTime<Utc>>,
}

/// One table of either version and how it differs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDiff {
    pub name: String,
    /// `None` = same rows and same `dump_sha256`.
    pub change: Option<FileChange>,
    pub rows_a: Option<u64>,
    pub rows_b: Option<u64>,
    pub dump_sha256_a: Option<String>,
    pub dump_sha256_b: Option<String>,
}

/// The comparison of two indexes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexComparison {
    pub added: u64,
    pub removed: u64,
    pub modified: u64,
    pub unchanged: u64,
    /// Bytes of the added / removed files.
    pub added_bytes: u64,
    pub removed_bytes: u64,
    /// Total of changed files matching the filter (for the paging).
    pub total: u64,
    /// The requested page of changed files, by path.
    pub files: Vec<FileDiff>,
    pub tables: Vec<TableDiff>,
}

/// Reads the indexes of stored versions (read-only SQLite over the sidecar file, with the
/// copy inside the zip as the fallback). Every method answers `Ok(None)` for a version
/// without index.
#[async_trait]
pub trait VersionIndexReader: Send + Sync {
    /// `true` if the version has an index (regenerating the sidecar from the zip if needed).
    async fn has_index(&self, version: &RepositoryPath) -> Result<bool, IndexError>;
    /// Everything but the files, plus statistics of the tree.
    async fn report(&self, version: &RepositoryPath) -> Result<Option<IndexReport>, IndexError>;
    /// One level of the tree (`dir` relative to the root, `""` = root): folders first.
    async fn list_dir(
        &self,
        version: &RepositoryPath,
        dir: &str,
        scope: DirScope,
    ) -> Result<Option<Vec<IndexDirEntry>>, IndexError>;
    /// Files matching `pattern`, at most `limit`, by path. Only reads the sidecar (never the
    /// zip): `None` when the version has no sidecar.
    async fn search(
        &self,
        version: &RepositoryPath,
        pattern: &FilePattern,
        limit: u32,
    ) -> Result<Option<Vec<IndexFile>>, IndexError>;
    /// Compares two versions (`a` = older): counts, one page of changed files (only of
    /// `change` if given) and every table.
    async fn compare(
        &self,
        a: &RepositoryPath,
        b: &RepositoryPath,
        change: Option<FileChange>,
        page: PageRequest,
    ) -> Result<Option<IndexComparison>, IndexError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sidecar_names() {
        assert_eq!(
            index_sidecar_name("2026-11-26_031500.zip", false),
            "2026-11-26_031500.index.sqlite"
        );
        assert_eq!(
            index_sidecar_name("2026-11-26_031500.zip.age", true),
            "2026-11-26_031500.index.sqlite.age"
        );
        assert_eq!(
            IndexFileStatus::parse("changed"),
            Some(IndexFileStatus::Changed)
        );
        assert!(IndexFileStatus::Changed.is_in_zip());
        assert!(!IndexFileStatus::Vanished.is_in_zip());
    }
}
