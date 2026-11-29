//! The deduplicated repositories as the pipelines see them (ADR-013, SDD §10.15, §11.1):
//! [`DedupRepositories`] opens the repository of a destination to write a version
//! ([`DedupWriter`]), to read one ([`crate::ports::ArchiveEntries`]), to adopt the tree a
//! run committed before a crash and to find the trees of a destination (`RebuildCatalog`).
//!
//! It also deletes the tree of a version (the retention, `DeleteVersion`), models the shared
//! space of the repository for the maximum space of the destination ([`RepositorySpace`])
//! and compacts it ([`DedupRepositories::compact`], SDD §10.16).
//!
//! The format (chunks, packs, segments, trees) lives in the `arka-dedup` crate, which only
//! the infrastructure knows. The application decides *what* to read (the change detection
//! of [`arka_domain::services::ChangeDetector`]) and when each step happens; the writer does
//! the chunking, the packing and the atomic writes.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use arka_domain::catalog::{DedupStats, RepositoryPath};
use arka_domain::services::RepositorySpace;
use arka_domain::services::{LocalIdentity, PreviousFile};
use arka_domain::shared::{ByteSize, DedupKeyId, PackId, PlanId, RunId, Sha256, VersionId};
use arka_domain::storage::Destination;
use async_trait::async_trait;
use futures::io::AsyncRead;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

use crate::ops::ports::RepositoryScan;
use crate::ports::{
    ArchiveEntries, ArchiveError, IndexFile, IndexMeta, StoreError, TransferContext,
};

/// What a run asks for when it opens the repository of its primary destination.
#[derive(Debug, Clone)]
pub struct DedupWriteRequest {
    pub run: RunId,
    pub plan: PlanId,
    /// The tree of the last available version of the plan in this destination (change
    /// detection), with the id of its version.
    pub previous: Option<(VersionId, RepositoryPath)>,
    /// A folder of the staging area of the run for the packs and the tree being built.
    pub staging: PathBuf,
    /// Stops the wait for the destination and every step of the write.
    pub cancel: CancellationToken,
}

/// Why a repository could not be opened for writing.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DedupOpenError {
    /// Another installation of Arka holds a live lock (the name of its computer).
    #[error("repository in use by {0}")]
    InUse(String),
    /// The repository has a format this Arka does not know (a newer one).
    #[error("unsupported repository: {0}")]
    Format(String),
    /// The repository was created encrypted and its destination no longer encrypts (`true`),
    /// or the other way round (`false`): a repository is never half encrypted (format §1).
    #[error("the repository encryption does not match its destination (encrypted: {0})")]
    EncryptionChanged(bool),
    /// The repository encrypts and this installation has no deduplication key it holds (or
    /// it must add its key to `key.age`): the destination has to be unlocked once.
    #[error("the destination must be unlocked to read its deduplication keys")]
    KeyLocked,
    /// The deduplication key of this installation could not be read or created.
    #[error("deduplication key unavailable: {0}")]
    Key(String),
    #[error("cancelled")]
    Cancelled,
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What reading a file added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddedFile {
    /// Bytes read.
    pub size: u64,
    /// SHA-256 of the file (lowercase hex).
    pub sha256: String,
    pub chunks: u64,
    /// Chunks that were neither in the repository nor earlier in this run.
    pub new_chunks: u64,
}

/// Counters of a write so far (progress and statistics).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct WriteStats {
    pub files_read: u64,
    pub files_reused: u64,
    /// Bytes of every stored file (read or reused).
    pub logical_bytes: u64,
    /// Bytes read from the source.
    pub read_bytes: u64,
    /// Bytes of the new chunks, uncompressed.
    pub new_raw_bytes: u64,
    /// Bytes of the packs uploaded so far.
    pub uploaded_bytes: u64,
    pub chunks_total: u64,
    pub chunks_new: u64,
    pub packs: u64,
}

/// What the check of the tree before the commit found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeCheck {
    pub files: u64,
    pub chunks: u64,
}

/// A committed version: its tree in the destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommittedVersion {
    /// The tree as stored: `target`, or `target.age` when the destination encrypts.
    pub file: RepositoryPath,
    /// Bytes of the tree as stored.
    pub tree_size: ByteSize,
    /// SHA-256 of the clear tree (`.tree.zst`): the SHA-256 of the version.
    pub sha256: Sha256,
    /// SHA-256 of the tree as stored (its `.sha256`, the copy's): the clear one unless the
    /// destination encrypts.
    pub stored_sha256: Sha256,
    /// The key of the destination the tree was encrypted with (`None`: in clear).
    pub key: Option<arka_domain::storage::KeyId>,
    pub stats: DedupStats,
}

/// A tree found in a destination that the registry does not know (adoption after a crash).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundTree {
    /// The clear name of the tree (`<version>.tree.zst`), the file of the version.
    pub file: RepositoryPath,
    pub tree_size: ByteSize,
    /// SHA-256 of the clear tree.
    pub sha256: Sha256,
    /// SHA-256 of the tree as stored (encrypted or not).
    pub stored_sha256: Sha256,
    /// The key of the destination it is encrypted with (`None`: in clear).
    pub key: Option<arka_domain::storage::KeyId>,
    pub stats: DedupStats,
    /// `created_at` of the tree.
    pub created_at: Option<chrono::DateTime<chrono::Utc>>,
    pub files: u64,
    pub directories: u64,
    pub warnings: u32,
}

/// The outcome of looking for the tree of an interrupted run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeAdoption {
    /// No uncataloged tree names the run.
    Nothing,
    /// A coherent tree: its `.sha256` matches and every chunk it names is indexed.
    Coherent(FoundTree),
    /// A tree of the run that cannot be trusted (it was deleted): the reason.
    Discarded {
        file: RepositoryPath,
        reason: String,
    },
}

/// Removes what an unfinished write left behind. Taken by the pipeline when the write
/// starts, so that `Cleanup` can call it even when the attempt was abandoned.
#[async_trait]
pub trait DedupCleanup: Send + Sync {
    /// Stops the uploads in flight, deletes the packs uploaded without a segment and
    /// releases the locks. Idempotent; returns how many objects it deleted.
    async fn cleanup(&self) -> u32;
}

/// One write of a version to the repository of the primary destination.
///
/// Order (ADR-013 §3): files are added (read and chunked, or reused from the previous
/// tree); packs are verified and uploaded as they close; [`Self::finish_packs`] uploads
/// the last one; [`Self::verify`] checks the tree; [`Self::commit`] writes the segment,
/// checks that every pack is present and only then writes the `.sha256` and the tree.
#[async_trait]
pub trait DedupWriter: Send {
    /// The epoch of the deduplication key.
    fn key(&self) -> DedupKeyId;
    /// The row of `path` in the previous tree, for the change detection.
    fn previous(&self, path: &str) -> Option<PreviousFile>;
    /// The cleanup of this write (see [`DedupCleanup`]).
    fn cleanup(&self) -> Arc<dyn DedupCleanup>;
    fn stats(&self) -> WriteStats;
    /// Reads, hashes and chunks a file. Source errors come back as
    /// [`ArchiveError::Source`] (the file is left out; the write goes on).
    async fn add_file(
        &mut self,
        row: IndexFile,
        local: Option<LocalIdentity>,
        data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<AddedFile, ArchiveError>;
    /// Takes the chunks and the SHA-256 of `row.path` from the previous tree without
    /// reading the file; the metadata come from `row` (the listing).
    async fn reuse(
        &mut self,
        row: IndexFile,
        local: Option<LocalIdentity>,
    ) -> Result<(), StoreError>;
    /// A row without content: folders, links, files that vanished or could not be read.
    async fn add_entry(&mut self, row: IndexFile) -> Result<(), StoreError>;
    /// Closes, verifies and uploads the last pack and waits for every upload.
    async fn finish_packs(&mut self, ctx: &TransferContext) -> Result<(), StoreError>;
    /// Every chunk the tree names is indexed or in a pack of this write.
    async fn verify(&mut self) -> Result<TreeCheck, StoreError>;
    /// Segment, presence check, `.sha256` and tree (the commit point). `target` is the
    /// tree (`<server>/<task>/<version>.tree.zst`).
    async fn commit(
        self: Box<Self>,
        meta: IndexMeta,
        target: &RepositoryPath,
        ctx: &TransferContext,
    ) -> Result<CommittedVersion, StoreError>;
}

/// What a compaction did (SDD §10.16).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompactionOutcome {
    /// Packs deleted: with nothing alive, rewritten, or leftovers of cut writes.
    pub packs_deleted: u32,
    /// Packs whose alive chunks were copied to new packs (counted in `packs_deleted` too).
    pub packs_repacked: u32,
    /// New packs written.
    pub packs_written: u32,
    /// Bytes freed in the destination (deleted minus rewritten).
    pub bytes_freed: ByteSize,
    /// Bytes of alive chunks copied to new packs.
    pub bytes_rewritten: ByteSize,
    /// What the packs left for later could still free (cap reached).
    pub deferred_bytes: ByteSize,
    /// Indexed packs that are not in the destination (`DedupRepositoryDamaged`): untouched.
    pub damaged: Vec<PackId>,
    /// Alive chunks no present pack holds.
    pub missing_chunks: u64,
    /// The pass stopped before the end (cancelled, or it gave the destination to a run):
    /// what it did is safe and the next pass goes on.
    pub interrupted: bool,
    /// The repository encrypts and its destination is locked: only whole packs were
    /// deleted (`deferred_bytes` says what unlocking it would free).
    pub locked: bool,
}

/// The deduplicated repositories of the destinations.
#[async_trait]
pub trait DedupRepositories: Send + Sync {
    /// Opens (initialising it the first time) the repository of `destination` for one
    /// write: waits for the destination (one writer per destination in this computer),
    /// takes the repository lock, removes what interrupted writes left, brings the local
    /// index cache up to date and loads the previous tree.
    async fn begin_write(
        &self,
        destination: &Destination,
        request: DedupWriteRequest,
    ) -> Result<Box<dyn DedupWriter>, DedupOpenError>;
    /// Opens a version to read its files: checks the tree against `sha256` and that every
    /// chunk it names is indexed in a present pack. Files are read chunk by chunk (only the
    /// packs of what is read), each chunk and each file checked while it is read.
    async fn open_version(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
        sha256: &Sha256,
        ctx: &TransferContext,
    ) -> Result<Box<dyn ArchiveEntries>, ArchiveError>;
    /// The tree of `run` in `folder` (`<server>/<task>`) that the registry does not know
    /// (`known` are the file names of the versions of the plan): adoption after a crash.
    async fn adopt(
        &self,
        destination: &Destination,
        folder: &str,
        run: RunId,
        known: &HashSet<String>,
    ) -> Result<TreeAdoption, StoreError>;
    /// The trees of `folders` (`<server>/<task>`) in `destination` (`RebuildCatalog`).
    async fn scan(
        &self,
        destination: &Destination,
        folders: &[String],
    ) -> Result<RepositoryScan, StoreError>;

    /// The destination was unlocked (`UnlockDestination`, "Recuperar Arka"): when its
    /// repository encrypts, its `key.age` brings the deduplication key back to the keychain
    /// of this installation if it has none (SDD §16.4). `true` if a key was adopted.
    async fn adopt_key(&self, destination: &Destination) -> Result<bool, StoreError> {
        let _ = destination;
        Ok(false)
    }

    /// Deletes the tree of a version (and its `.sha256`) from the repository of
    /// `destination` and uncounts its references (SDD §7.5): its chunks stay until the
    /// compaction. `false`: this destination has no repository this Arka can open (the
    /// caller deletes the files through the store).
    async fn delete_tree(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
    ) -> Result<bool, StoreError> {
        let _ = (destination, tree);
        Ok(false)
    }

    /// The space of the repository of `destination` (`None`: it has none). `trees` maps the
    /// key of each tree the registry knows to its version and plan; a tree it does not know
    /// still counts (and is never freed).
    async fn space(
        &self,
        destination: &Destination,
        trees: &HashMap<String, (VersionId, PlanId)>,
    ) -> Result<Option<RepositorySpace>, StoreError> {
        let _ = (destination, trees);
        Ok(None)
    }

    /// Whether a compaction is due after a retention (ADR-013 §5): the garbage estimated
    /// from the local cache, without I/O, is over the greater of 5 % of the physical space
    /// and 256 MiB, and the last one was more than 24 h ago (volumes) or 7 days (remote).
    async fn compaction_due(&self, destination: &Destination) -> Result<bool, StoreError> {
        let _ = destination;
        Ok(false)
    }

    /// Compacts the repository of `destination` (SDD §10.16): waits for the destination
    /// (one writer per destination), takes the repository lock, plans with the domain's
    /// `PrunePlanner` and frees the space of the deleted versions in the safe order. Gives
    /// the destination up to a run that needs it (`interrupted`). Idempotent.
    async fn compact(
        &self,
        destination: &Destination,
        cancel: &CancellationToken,
    ) -> Result<CompactionOutcome, DedupOpenError> {
        let _ = (destination, cancel);
        Ok(CompactionOutcome::default())
    }
}

/// No deduplicated repositories (tests, and the installations without them).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoDedupRepositories;

#[async_trait]
impl DedupRepositories for NoDedupRepositories {
    async fn begin_write(
        &self,
        _destination: &Destination,
        _request: DedupWriteRequest,
    ) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
        Err(DedupOpenError::Format(
            "copias incrementales no disponibles".into(),
        ))
    }

    async fn open_version(
        &self,
        _destination: &Destination,
        _tree: &RepositoryPath,
        _sha256: &Sha256,
        _ctx: &TransferContext,
    ) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
        Err(ArchiveError::Corrupt(
            "copias incrementales no disponibles".into(),
        ))
    }

    async fn adopt(
        &self,
        _destination: &Destination,
        _folder: &str,
        _run: RunId,
        _known: &HashSet<String>,
    ) -> Result<TreeAdoption, StoreError> {
        Ok(TreeAdoption::Nothing)
    }

    async fn scan(
        &self,
        _destination: &Destination,
        _folders: &[String],
    ) -> Result<RepositoryScan, StoreError> {
        Ok(RepositoryScan::default())
    }
}
