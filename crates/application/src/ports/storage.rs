//! Staging area, destinations of the versions and the zip archiver.

use std::path::{Path, PathBuf};

use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, RunId, Sha256};
use arka_domain::tasks::{CompressionLevel, CompressionMethod, RepoSubdir};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::{AsyncRead, AsyncWrite};

use super::{ArchiveError, StoreError, TransferContext};

// --- Staging area --------------------------------------------------------------------------

/// The staging area of this Mac (SDD §12.1, ADR-011): every version is built and verified
/// here before it is delivered to its destinations. Nothing is left after a run.
#[async_trait]
pub trait StagingArea: Send + Sync {
    /// Free space of the staging volume.
    async fn free_space(&self) -> Result<ByteSize, StoreError>;
    /// `staging/<run>/`, created with `0700` if needed.
    async fn dir(&self, run: RunId) -> Result<PathBuf, StoreError>;
    /// Absolute path of `staging/<run>/<name>` (creating the folder), where the archiver
    /// writes the version.
    async fn path(&self, run: RunId, name: &str) -> Result<PathBuf, StoreError>;
    /// Creates (truncates) `staging/<run>/<name>` for writing.
    async fn writer(
        &self,
        run: RunId,
        name: &str,
    ) -> Result<Box<dyn AsyncWrite + Unpin + Send>, StoreError>;
    /// Opens `staging/<run>/<name>` for reading.
    async fn reader(
        &self,
        run: RunId,
        name: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError>;
    /// Deletes `staging/<run>/` recursively. Idempotent.
    async fn cleanup(&self, run: RunId) -> Result<(), StoreError>;
    /// The SHA-256 of a file of this computer: a staged file or a version read in place from
    /// a volume. The synchronizer checks the copy it is about to deliver against the
    /// SHA-256 of the version (SDD §10.6).
    async fn sha256(&self, path: &Path) -> Result<Sha256, StoreError>;
}

// --- Destinations --------------------------------------------------------------------------

/// A version file stored in a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredFile {
    pub path: RepositoryPath,
    pub size: ByteSize,
}

/// State of a destination (Mac node, `repository://status`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryStatus {
    /// Where the destination keeps its repository (a folder for volumes).
    pub root: PathBuf,
    pub mounted: bool,
    pub total: ByteSize,
    pub free: ByteSize,
}

/// A folder entry while choosing the root of a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseEntry {
    pub name: String,
    /// `/`-separated, relative to the root of the volume or absolute on the server.
    pub path: String,
    pub is_dir: bool,
    pub size: Option<u64>,
    /// It holds `.arka-repository.json`.
    pub is_repository: bool,
}

/// What the destination may do with the staged file it receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Delivery {
    /// The staged file is not needed afterwards: a volume may rename it (no copy).
    Move,
    /// The staged file must stay (other destinations still need it).
    Copy,
}

/// A destination of versions (ADR-011): this Mac, a disk, a NAS, a server or the cloud. Every
/// implementation keeps the repository layout of SDD §12 and passes the same contract
/// battery.
///
/// Invariant: a version is never visible with its final name until it is complete, and a
/// stored version always has its `.sha256` sidecar.
#[async_trait]
pub trait DestinationStore: Send + Sync {
    async fn status(&self) -> Result<RepositoryStatus, StoreError>;
    /// Free space (`Unavailable` if the destination cannot be reached).
    async fn free_space(&self) -> Result<ByteSize, StoreError>;
    /// Delivers a verified file of the staging area to `target`, writes its sidecar and
    /// makes it visible atomically. On error nothing is left with the final name. Honours the
    /// cancellation of `ctx` and reports the bytes delivered.
    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError>;
    /// Deletes a version file and its sidecars (`.sha256` and the index). A missing file is
    /// `NotFound`.
    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError>;
    /// Delivers the index of the version `version` (a file of the staging area) next to it as
    /// `<version>.index.sqlite` ([`super::index_sidecar_name`]), atomically like
    /// [`Self::store`]: a temporary name, then a rename. Replaces an existing index (the
    /// sidecar can be regenerated). Destinations that cannot keep it answer `Unavailable`.
    async fn store_index(
        &self,
        file: &Path,
        version: &RepositoryPath,
        delivery: Delivery,
    ) -> Result<(), StoreError> {
        let _ = (file, delivery);
        Err(StoreError::Unavailable(format!(
            "{version}: this destination does not keep indexes"
        )))
    }
    /// The sidecar index of a version on this computer (whether it exists or not), when the
    /// destination is a local volume.
    fn index_file(&self, version: &RepositoryPath) -> Option<PathBuf> {
        let _ = version;
        None
    }
    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError>;
    /// Deletes what a crashed or interrupted delivery left in a plan folder (temporary files
    /// and sidecars without a version). Returns how many.
    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError>;
    /// Opens a stored version for reading (restores: `Fetching`). A missing file is
    /// `NotFound`. Destinations that cannot be read back answer `Unavailable`.
    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        Err(StoreError::Unavailable(format!(
            "{path} cannot be read from this destination"
        )))
    }
    /// The file of a stored version on this computer, when the destination is a local volume
    /// (a restore then reads it in place instead of copying it to the staging area).
    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        let _ = path;
        None
    }
    /// Lists a folder (`dir`: relative to the volume root, or absolute on a server) to choose
    /// the root of the destination (`BrowseDestination`).
    async fn browse(&self, dir: &str) -> Result<Vec<BrowseEntry>, StoreError> {
        Err(StoreError::Unavailable(format!(
            "{dir}: this destination cannot be browsed"
        )))
    }
    /// The versions found in the repository of the destination (`RebuildCatalog` over every
    /// connected destination). Destinations that cannot be scanned answer `Unavailable`.
    async fn scan(&self) -> Result<crate::ops::ports::RepositoryScan, StoreError> {
        Err(StoreError::Unavailable(
            "this destination cannot be scanned".into(),
        ))
    }
    /// The file system of the destination (`fat32`…), when it is a volume.
    fn file_system(&self) -> Option<arka_domain::storage::FileSystemKind> {
        None
    }
    /// The SHA-256 of a stored version as it is now in the destination (the check of a
    /// transfer, SDD §6.11.2). `None` when the destination cannot hash it cheaply (remote
    /// destinations: their atomic upload already checks the size).
    async fn checksum(&self, path: &RepositoryPath) -> Result<Option<Sha256>, StoreError> {
        let _ = path;
        Ok(None)
    }
    /// The index of a version kept only encrypted (`.index.sqlite.age`), decrypted into a
    /// private folder when its destination is unlocked (`StoreError::Locked` otherwise).
    /// `Ok(None)` when there is none (SDD §12.3).
    async fn decrypted_index(
        &self,
        version: &RepositoryPath,
    ) -> Result<Option<PathBuf>, StoreError> {
        let _ = version;
        Ok(None)
    }
    /// Reads a small file of the own folder of the repository, `.arka/` (`name` relative to
    /// it, like `keys/identity.age`, SDD §16.2). `Ok(None)`: it does not exist.
    async fn read_meta(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        Err(StoreError::Unavailable(format!(
            ".arka/{name}: this destination keeps no files of its own"
        )))
    }
    /// Writes (replaces atomically) a small file of `.arka/`.
    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        let _ = bytes;
        Err(StoreError::Unavailable(format!(
            ".arka/{name}: this destination keeps no files of its own"
        )))
    }
    /// Removes a file of `.arka/` (absent is fine).
    async fn remove_meta(&self, name: &str) -> Result<(), StoreError> {
        let _ = name;
        Ok(())
    }
    /// Renames the whole repository of the destination to `new_root` in place (same volume
    /// or server: `MoveDestinationRoot`, SDD §6.11.2). `Ok(false)` when it cannot (another
    /// file system, the folder exists…): the caller copies the versions instead.
    async fn rename_root(&self, new_root: &str) -> Result<bool, StoreError> {
        let _ = new_root;
        Ok(false)
    }
}

/// The folder of the files of Arka in every repository (keys, snapshots, SDD §16.2).
pub const META_DIR: &str = ".arka";

/// A name of [`DestinationStore::read_meta`] / [`DestinationStore::write_meta`]: relative,
/// `/`-separated, with plain segments (letters, digits, `.`, `-`, `_`; no `..`).
#[must_use]
pub fn valid_meta_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name.split('/').all(|seg| {
            !seg.is_empty()
                && seg != "."
                && seg != ".."
                && seg
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        })
}

// --- Archiver ------------------------------------------------------------------------------

/// Compression of a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveOptions {
    pub method: CompressionMethod,
    pub level: CompressionLevel,
}

/// Metadata of an entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryMeta {
    /// Expected size, when known (progress).
    pub size: Option<u64>,
    pub modified: Option<DateTime<Utc>>,
    pub unix_mode: Option<u32>,
}

/// What an entry added to the archive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EntryStats {
    /// Uncompressed bytes read from the source.
    pub bytes: u64,
    /// CRC-32 of the entry, when the archiver computes it.
    pub crc32: Option<u32>,
    /// SHA-256 of the entry, computed while it was compressed (no re-read).
    pub sha256: Option<[u8; 32]>,
}

/// Result of closing an archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveSummary {
    pub entries: u64,
    /// Sum of the uncompressed entries.
    pub original_size: ByteSize,
    /// Size of the zip file.
    pub stored_size: ByteSize,
}

/// Result of a verification (CRC of every entry + SHA-256 of the file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedArchive {
    pub sha256: Sha256,
    pub entries: u64,
    pub size: ByteSize,
}

/// Writes and verifies zip files. **Async**: the adapter runs the CPU work in
/// `spawn_blocking` internally, so the application does not depend on a runtime.
#[async_trait]
pub trait Archiver: Send + Sync {
    /// Starts an archive at `path` (a file of the [`StagingArea`]).
    async fn begin(
        &self,
        path: &Path,
        options: &ArchiveOptions,
    ) -> Result<Box<dyn ArchiveWriter>, ArchiveError>;
    /// Re-reads the archive, checks every CRC and computes the SHA-256 of the file.
    /// Reports verified bytes; corrupt data → [`ArchiveError::Corrupt`].
    async fn verify(
        &self,
        path: &Path,
        ctx: &TransferContext,
    ) -> Result<VerifiedArchive, ArchiveError>;
}

/// An archive being written. Dropping it without `finish` leaves an invalid file in the
/// staging area, deleted in `Cleanup`.
#[async_trait]
pub trait ArchiveWriter: Send {
    /// Streams `reader` into a new entry. Reports bytes read and honours the cancellation.
    /// If reading fails ([`ArchiveError::Source`]) the entry is discarded and the archive
    /// remains usable.
    async fn add_entry(
        &mut self,
        name: &str,
        meta: EntryMeta,
        reader: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<EntryStats, ArchiveError>;
    /// Adds a small in-memory entry (`manifest.json`).
    async fn add_bytes(&mut self, name: &str, bytes: Vec<u8>) -> Result<EntryStats, ArchiveError>;
    /// Compressed size of every closed entry written so far (`(name, bytes)`); the last
    /// entry is only closed once the next one starts. Empty if the archiver does not know.
    async fn entry_sizes(&mut self) -> Result<Vec<(String, u64)>, ArchiveError> {
        Ok(Vec::new())
    }
    /// Writes the central directory and flushes the file.
    async fn finish(self: Box<Self>) -> Result<ArchiveSummary, ArchiveError>;
}
