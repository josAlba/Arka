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

use arka_time::Timestamp;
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
    pub created_at: Option<Timestamp>,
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
    /// A tree of the run that cannot be confirmed (a missing `.sha256`, a cache that does
    /// not know every chunk…). It is left in the destination: a tree present there is a
    /// confirmed version (ADR-013 §3), and deleting it would turn its packs into garbage.
    Unconfirmed {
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
/// the last one; [`Self::verify`] checks the tree; [`Self::commit`] checks that every pack
/// is present, writes the segment and only then writes the `.sha256` and the tree.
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

/// How [`DedupRepositories::replicate`] takes the destination it writes to (one writer
/// per destination in this computer).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetLock {
    /// The caller already holds it (the synchronizer, a transfer).
    Held,
    /// Waits for it at most this long (a run delivering its copies): busy longer, the copy
    /// stays pending for the synchronizer.
    Wait(std::time::Duration),
}

/// One version to copy from the repository of a destination to another one (ADR-013 §6).
#[derive(Debug, Clone)]
pub struct ReplicateRequest {
    /// The plan of the version (the owner of its tree in the local cache).
    pub plan: PlanId,
    /// The tree as the registry names it (`<server>/<task>/<version>.tree.zst`, clear).
    pub tree: RepositoryPath,
    /// SHA-256 of the clear tree (the SHA-256 of the version).
    pub sha256: Sha256,
    pub lock: TargetLock,
}

/// A version copied to another repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicatedCopy {
    /// The tree as stored in the new destination (`.age` when it encrypts).
    pub file: RepositoryPath,
    /// What the copy added to the destination: the packs, the segment and the tree sent.
    pub stored_size: ByteSize,
    /// SHA-256 of the tree as stored there (its `.sha256`).
    pub stored_sha256: Sha256,
    /// The key of the destination it was encrypted with (`None`: in clear).
    pub key: Option<arka_domain::storage::KeyId>,
    /// Chunks the destination lacked and received.
    pub chunks_sent: u64,
    /// Chunks of the version it already had.
    pub chunks_present: u64,
    /// Bytes of the packs sent (as stored, encrypted when it encrypts).
    pub pack_bytes_sent: u64,
    /// The tree was already there with every chunk it names: nothing was written.
    pub already_there: bool,
}

/// Why a version could not be copied to another repository.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ReplicateError {
    /// Reading the source: `Locked` (encrypted and locked: the copy waits), unreachable
    /// or a hiccup (transient), `NotFound` (the source lacks the tree or chunks of it:
    /// another source may have them).
    #[error("source: {0}")]
    Source(StoreError),
    /// Opening or writing the destination.
    #[error("destination: {0}")]
    Target(DedupOpenError),
    /// The destination stayed busy (`TargetLock::Wait`): the copy waits.
    #[error("destination busy")]
    Busy,
    #[error("cancelled")]
    Cancelled,
}

impl ReplicateError {
    /// Worth retrying later: the copy stays pending. The others fail it.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Source(e) => !matches!(e, StoreError::NotFound(_)),
            Self::Busy | Self::Cancelled => true,
            Self::Target(DedupOpenError::Store(e)) => e.is_transient(),
            Self::Target(
                DedupOpenError::InUse(_) | DedupOpenError::KeyLocked | DedupOpenError::Cancelled,
            ) => true,
            Self::Target(_) => false,
        }
    }

    /// The store error of a permanent failure (its code and message for the copy).
    #[must_use]
    pub fn as_store_error(&self) -> StoreError {
        match self {
            Self::Source(e) | Self::Target(DedupOpenError::Store(e)) => e.clone(),
            other => StoreError::Io(other.to_string()),
        }
    }
}

/// How much of a repository one pass of the periodic verification reads (ADR-013 §7): at
/// least `share_percent` of its packs and, while there are packs left, at least
/// `min_bytes`; the next pass goes on where this one stopped, so with the default (5 %)
/// every pack has been read after 20 passes at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackSample {
    pub share_percent: u8,
    pub min_bytes: u64,
}

impl Default for PackSample {
    fn default() -> Self {
        Self {
            share_percent: 5,
            min_bytes: 2 * 1024 * 1024 * 1024,
        }
    }
}

/// What a check of the packs of a repository found (SDD §10.8).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackCheck {
    /// Packs the index names.
    pub packs: u64,
    /// Packs read in this pass (the rotating sample).
    pub checked: u64,
    /// Bytes of those packs, as stored.
    pub bytes: u64,
    /// Their content was checked too (tables, zstd and HMAC): the repository is in clear or
    /// its destination is unlocked. Otherwise only their SHA-256 and size.
    pub deep: bool,
    /// Packs found damaged or absent in this pass (they were fine before).
    pub damaged: Vec<PackId>,
    /// Packs marked damaged that are still damaged.
    pub still_damaged: u64,
    /// Packs marked damaged that are fine again.
    pub recovered: Vec<PackId>,
    /// Chunks some tree names that no present pack holds.
    pub lost_chunks: u64,
    /// The trees (as stored: `<server>/<task>/<version>.tree.zst[.age]`) that name lost
    /// chunks: their copies are corrupt.
    pub damaged_trees: Vec<String>,
    /// The rotation reached the end of the packs in this pass (a whole cycle ended).
    pub cycle_complete: bool,
}

/// The state of the tree of a deduplicated copy (`VerifyVersion`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TreeHealth {
    /// The tree matches its SHA-256 and every chunk it names can be read.
    Intact,
    /// The tree is not in the destination.
    Missing,
    /// The tree does not match the SHA-256 of the copy (`actual`).
    Corrupt { actual: Sha256 },
    /// The tree is fine but it names chunks no present pack holds.
    Damaged { lost_chunks: u64 },
}

/// What a repair of a repository from other destinations did ("Reparar", SDD §10.8).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepairOutcome {
    /// Chunks the trees of the repository name that it could not read.
    pub lost_chunks: u64,
    /// Of those, copied from other destinations.
    pub repaired_chunks: u64,
    /// Bytes written to the repository (packs and segments).
    pub bytes_written: u64,
    /// The destinations the chunks came from.
    pub sources: Vec<arka_domain::shared::DestinationId>,
    /// Destinations that could have them but are encrypted and locked.
    pub locked_sources: Vec<arka_domain::shared::DestinationId>,
}

impl RepairOutcome {
    #[must_use]
    pub fn still_lost(&self) -> u64 {
        self.lost_chunks.saturating_sub(self.repaired_chunks)
    }
}

/// A deduplicated version written as a plain zip (`ExportVersionAsZip`, SDD §16.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedZip {
    pub path: PathBuf,
    pub size: ByteSize,
    /// SHA-256 of the zip.
    pub sha256: Sha256,
    pub files: u64,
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

    /// Copies a version from the repository of `from` to the one of `to` (ADR-013 §6):
    /// only the chunks `to` lacks are read from `from` (in place on a volume, decrypted
    /// when it encrypts) and written to new packs for `to` (encrypted for it when it
    /// encrypts), in the safe order: packs → segment → presence check → `.sha256` → tree
    /// (read back and checked). Repeating it after a cut sends only what is still missing.
    async fn replicate(
        &self,
        from: &Destination,
        to: &Destination,
        request: ReplicateRequest,
        ctx: &TransferContext,
    ) -> Result<ReplicatedCopy, ReplicateError> {
        let _ = (from, to, request, ctx);
        Err(ReplicateError::Target(DedupOpenError::Format(
            "copias incrementales no disponibles".into(),
        )))
    }

    /// Checks the packs of the repository of `destination` (the periodic verification,
    /// SDD §10.8): the presence and size of every indexed pack, and a rotating sample read
    /// back (SHA-256 against its name; tables, zstd and HMAC too when it can be decrypted).
    /// A damaged or absent pack is marked in the local cache, so the next copy writes its
    /// chunks again (self-repair). `None`: the destination has no repository.
    async fn check_packs(
        &self,
        destination: &Destination,
        sample: PackSample,
        ctx: &TransferContext,
    ) -> Result<Option<PackCheck>, StoreError> {
        let _ = (destination, sample, ctx);
        Ok(None)
    }

    /// The state of the tree `file` (as stored, `.age` included) of a copy in
    /// `destination` whose SHA-256 must be `expected`: the tree itself and whether every
    /// chunk it names can be read. `None`: the destination has no repository.
    async fn verify_tree(
        &self,
        destination: &Destination,
        file: &RepositoryPath,
        expected: &Sha256,
        ctx: &TransferContext,
    ) -> Result<Option<TreeHealth>, StoreError> {
        let _ = (destination, file, expected, ctx);
        Ok(None)
    }

    /// Writes again to the repository of `target` the chunks its trees name and it cannot
    /// read, copied from the repositories of `sources` that have them (in the safe order:
    /// packs → segment → presence check).
    async fn repair(
        &self,
        target: &Destination,
        sources: &[Destination],
        ctx: &TransferContext,
    ) -> Result<RepairOutcome, ReplicateError> {
        let _ = (target, sources, ctx);
        Ok(RepairOutcome::default())
    }

    /// Writes the version `tree` of `destination` as a plain zip named `name` (or
    /// `name (2)`… if taken) in `folder` of this computer, with its `manifest.json` and its
    /// index like a zip version and its `.sha256` next to it, every file checked against
    /// its SHA-256 while it is read. Nothing is left in `folder` if it fails.
    async fn export_zip(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
        sha256: &Sha256,
        folder: &std::path::Path,
        name: &str,
        ctx: &TransferContext,
    ) -> Result<ExportedZip, ArchiveError> {
        let _ = (destination, tree, sha256, folder, name, ctx);
        Err(ArchiveError::Corrupt(
            "copias incrementales no disponibles".into(),
        ))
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
