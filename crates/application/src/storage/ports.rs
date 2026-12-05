//! Ports of the Storage context (SDD §11.1): the destinations, their stores, the volumes of
//! this computer and the hooks the copy synchronizer and the encryption (SDD §16.1) plug into.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_domain::inventory::SecretRef;
use arka_domain::shared::{ByteSize, DestinationId, TransferId};
use arka_domain::storage::{
    Destination, DestinationName, DestinationTransfer, FileSystemKind, VolumeUuid,
};
use async_trait::async_trait;
use futures::stream::BoxStream;
use secrecy::SecretString;

use crate::ports::{DestinationStore, RepoError, StoreError};

/// `destinations`: the aggregate and its events in one transaction.
#[async_trait]
pub trait DestinationRepository: Send + Sync {
    async fn get(&self, id: DestinationId) -> Result<Option<Destination>, RepoError>;
    /// Every destination that was not removed, *Este Mac* first.
    async fn list(&self) -> Result<Vec<Destination>, RepoError>;
    /// A live destination with that name (case-insensitive).
    async fn find_by_name(&self, name: &DestinationName) -> Result<Option<Destination>, RepoError>;
    async fn save(&self, destination: &mut Destination) -> Result<(), RepoError>;
}

/// The [`DestinationStore`] of each destination (OCP: one implementation per family,
/// registered in the infrastructure's `DestinationRegistry`).
#[async_trait]
pub trait DestinationStores: Send + Sync {
    /// The store of `destination` (built once and cached; a changed location rebuilds it).
    async fn store(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn DestinationStore>, StoreError>;
    /// The store of a destination **draft** (not saved yet), reading its credentials from
    /// `secrets` instead of the keychain: the wizard browses the folders of a remote
    /// destination right after a successful "Probar" without writing anything (`BrowseDestination`).
    /// The default ignores the overrides (a store that needs no secret).
    async fn store_with_secrets(
        &self,
        destination: &Destination,
        secrets: &[(SecretRef, SecretString)],
    ) -> Result<Arc<dyn DestinationStore>, StoreError> {
        let _ = secrets;
        self.store(destination).await
    }
    /// Forget the cached store (the destination changed or was removed).
    fn forget(&self, destination: DestinationId);
    /// Waits until no write to `destination` is in flight (`EjectDestination`).
    async fn wait_idle(&self, destination: DestinationId);
    /// The objects of the deduplicated repository of `destination` (ADR-013 §3): built and
    /// cached with its store. `Unavailable` when the destination family does not hold
    /// deduplicated repositories.
    async fn objects(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn super::objects::RepositoryObjects>, StoreError> {
        Err(StoreError::Unavailable(format!(
            "{} cannot hold a deduplicated repository",
            destination.name()
        )))
    }
}

/// What the OS reports a volume is (DiskArbitration, `GetDriveType`, `/sys/block`). The user
/// may correct the destination kind it suggests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VolumeKind {
    /// The disk of the system (or another internal disk).
    Internal,
    /// A disk through USB / Thunderbolt.
    External,
    /// A pen drive or a memory card.
    Removable,
    /// A network share (SMB, NFS, AFP).
    Network,
}

impl VolumeKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::External => "external",
            Self::Removable => "removable",
            Self::Network => "network",
        }
    }
}

/// A mounted volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VolumeInfo {
    pub uuid: VolumeUuid,
    /// The name the user sees (`KINGSTON`, `Backup SSD`).
    pub name: String,
    pub mount_point: PathBuf,
    pub kind: VolumeKind,
    pub file_system: FileSystemKind,
    pub total: ByteSize,
    pub free: ByteSize,
    pub read_only: bool,
    /// The volume of the system (`/`, `C:\`).
    pub is_system: bool,
}

/// Mount and unmount of a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VolumeEvent {
    Mounted(VolumeInfo),
    Unmounted { uuid: VolumeUuid },
}

/// The volumes of this computer (SDD §11.1): DiskArbitration (or the mount table) on macOS,
/// volume GUIDs on Windows and `/dev/disk/by-uuid` on Linux. The infrastructure keeps the
/// list fresh in the background, so `mounted` and `locate` are cheap.
#[async_trait]
pub trait VolumeWatcher: Send + Sync {
    /// The mounted volumes (the system volume included).
    fn mounted(&self) -> Vec<VolumeInfo>;
    /// Mounts and unmounts from now on.
    fn subscribe(&self) -> BoxStream<'static, VolumeEvent>;
    /// The volume holding `path` (the deepest mount point that contains it).
    fn locate(&self, path: &Path) -> Option<VolumeInfo>;
    /// Unmounts it safely (the caller waits for the writes first).
    async fn eject(&self, volume: &VolumeUuid) -> Result<(), StoreError>;
    /// Reads the list again now (after a mount the OS just did).
    async fn refresh(&self);
}

/// The mounted volume with `uuid`, if any.
#[must_use]
pub fn mounted_volume(watcher: &dyn VolumeWatcher, uuid: &VolumeUuid) -> Option<VolumeInfo> {
    watcher.mounted().into_iter().find(|v| v.uuid == *uuid)
}

/// The file actually delivered to a destination when it encrypts its copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedFile {
    /// The encrypted file, in the staging area.
    pub path: PathBuf,
    /// Suffix added to the repository name (`.age`).
    pub suffix: String,
    /// SHA-256 of the encrypted file (its `.sha256`, SDD §16.1.6).
    pub sha256: arka_domain::shared::Sha256,
    /// The key it was encrypted with (recorded in the copy).
    pub key: arka_domain::storage::KeyId,
}

/// Encrypts the copy of a destination with `age` before it is delivered (SDD §16.1).
/// `None` when the destination keeps its copies in clear. The pipeline and the synchronizer
/// call it for every delivery.
#[async_trait]
pub trait CopyEncryptor: Send + Sync {
    async fn seal(
        &self,
        destination: &Destination,
        staged: &Path,
    ) -> Result<Option<SealedFile>, StoreError>;
}

/// No destination encrypts (tests, and a build without encryption).
#[derive(Debug, Clone, Copy, Default)]
pub struct ClearCopies;

#[async_trait]
impl CopyEncryptor for ClearCopies {
    async fn seal(
        &self,
        _destination: &Destination,
        _staged: &Path,
    ) -> Result<Option<SealedFile>, StoreError> {
        Ok(None)
    }
}

/// [`CopyEncryptor`] over the [`super::crypto::Encryptor`] port: the staged file is
/// encrypted with the **public** key of the destination next to it
/// (`<file>.<destination>.age`), so no password is needed.
pub struct SealingCopies {
    encryptor: Arc<dyn super::crypto::Encryptor>,
}

impl SealingCopies {
    #[must_use]
    pub fn new(encryptor: Arc<dyn super::crypto::Encryptor>) -> Self {
        Self { encryptor }
    }
}

#[async_trait]
impl CopyEncryptor for SealingCopies {
    async fn seal(
        &self,
        destination: &Destination,
        staged: &Path,
    ) -> Result<Option<SealedFile>, StoreError> {
        let Some(encryption) = destination.encryption() else {
            return Ok(None);
        };
        let name = staged.file_name().map_or_else(
            || "version".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        let output = staged.with_file_name(format!(
            "{name}.{}{}",
            destination.id(),
            arka_domain::catalog::SEALED_SUFFIX
        ));
        let sha256 = self
            .encryptor
            .encrypt_file(&encryption.recipient, staged, &output)
            .await?;
        Ok(Some(SealedFile {
            path: output,
            suffix: arka_domain::catalog::SEALED_SUFFIX.to_owned(),
            sha256,
            key: encryption.key.clone(),
        }))
    }
}

/// Pokes the copy synchronizer (SDD §10.6): "Entregar ahora", a destination that came back.
pub trait SyncTrigger: Send + Sync {
    /// Deliver the pending copies of `destination` (all destinations with `None`) now.
    fn deliver_now(&self, destination: Option<DestinationId>);
}

/// Nothing to poke (tests, or before the synchronizer starts).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoSync;

impl SyncTrigger for NoSync {
    fn deliver_now(&self, _destination: Option<DestinationId>) {}
}

/// After a delivery to a destination (`Storing` and the synchronizer): the composition root
/// measures its space (SDD §10.9) without blocking the delivery.
pub trait DeliveryObserver: Send + Sync {
    fn delivered(&self, destination: DestinationId);
}

/// Nobody observes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoObserver;

impl DeliveryObserver for NoObserver {
    fn delivered(&self, _destination: DestinationId) {}
}

/// `destination_transfers` (SDD §6.11.2): the aggregate and its events in one transaction.
#[async_trait]
pub trait TransferRepository: Send + Sync {
    async fn get(&self, id: TransferId) -> Result<Option<DestinationTransfer>, RepoError>;
    async fn save(&self, transfer: &mut DestinationTransfer) -> Result<(), RepoError>;
    /// The transfers queued or running.
    async fn active(&self) -> Result<Vec<DestinationTransfer>, RepoError>;
    /// The most recent transfers, newest first.
    async fn recent(&self, limit: u32) -> Result<Vec<DestinationTransfer>, RepoError>;
}

/// Runs the transfers in the background (one at a time per destination, with the
/// semaphore of the synchronizer).
pub trait TransferRuntime: Send + Sync {
    /// Starts (or queues) the transfer.
    fn submit(&self, id: TransferId);
    /// Cancels it if it is running. `true` if it was: the runtime finishes it as cancelled.
    fn cancel(&self, id: TransferId) -> bool;
}

/// No runtime (tests of the handlers, or before it starts).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTransferRuntime;

impl TransferRuntime for NoTransferRuntime {
    fn submit(&self, _id: TransferId) {}
    fn cancel(&self, _id: TransferId) -> bool {
        false
    }
}

// --- Read side -----------------------------------------------------------------------------

/// A destination as the read model keeps it (`rm_destinations`): the aggregate denormalised
/// with the counts of its copies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationRow {
    pub destination: Destination,
    /// Available copies kept here and their bytes.
    pub versions: u32,
    pub used_bytes: u64,
    pub pending: u32,
    pub failed: u32,
    pub last_delivery_at: Option<chrono::DateTime<chrono::Utc>>,
    /// Plans that use it, and those whose primary it is.
    pub plans: u32,
    pub primary_of: u32,
}

/// A copy of a version in a destination (`rm_versions.copies_json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyRow {
    pub version_id: arka_domain::shared::VersionId,
    pub plan_id: arka_domain::shared::PlanId,
    pub plan_name: String,
    pub server_name: String,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub file: String,
    pub role: arka_domain::tasks::TargetRole,
    /// `pending` | `available` | `missing` | `corrupt` | `failed` | `deleted`.
    pub state: String,
    pub bytes: u64,
    pub pending_since: Option<chrono::DateTime<chrono::Utc>>,
    pub message: Option<String>,
}

/// The speed statistics of a destination (`rm_destination_stats`, SDD §6.11.1): its last
/// measured transfers, its connection changes and its deliveries of the last 30 days.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct DestinationStatsRow {
    pub destination: DestinationId,
    /// Oldest first.
    pub samples: Vec<arka_domain::storage::SpeedSample>,
    /// `(when, connected)`, oldest first.
    pub changes: Vec<(chrono::DateTime<chrono::Utc>, bool)>,
    pub delivered: u32,
    pub failed: u32,
}

/// Reads `rm_destination_stats`.
#[async_trait]
pub trait DestinationStatsReader: Send + Sync {
    async fn all(&self) -> Result<Vec<DestinationStatsRow>, RepoError>;
}

/// No statistics (tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoStats;

#[async_trait]
impl DestinationStatsReader for NoStats {
    async fn all(&self) -> Result<Vec<DestinationStatsRow>, RepoError> {
        Ok(Vec::new())
    }
}

/// What the quick measure of a destination gave (SDD §6.11.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeMeasure {
    pub bytes: ByteSize,
    pub write_ms: u64,
    /// `None` when the file could not be read back in time.
    pub read_ms: Option<u64>,
}

/// The quick measure of "Probar": writes a temporary file of `bytes` with the atomic write of
/// the store, reads it back and deletes it (always, also when it is cancelled or takes more
/// than 30 s).
#[async_trait]
pub trait SpeedProbe: Send + Sync {
    async fn measure(
        &self,
        store: Arc<dyn DestinationStore>,
        bytes: ByteSize,
    ) -> Result<ProbeMeasure, StoreError>;
}

/// No measure (tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProbe;

#[async_trait]
impl SpeedProbe for NoProbe {
    async fn measure(
        &self,
        _store: Arc<dyn DestinationStore>,
        _bytes: ByteSize,
    ) -> Result<ProbeMeasure, StoreError> {
        Err(StoreError::Unavailable("no speed probe".into()))
    }
}

/// `rm_destinations` and the copies of `rm_versions`.
#[async_trait]
pub trait DestinationReader: Send + Sync {
    async fn list(&self) -> Result<Vec<DestinationRow>, RepoError>;
    async fn get(&self, id: DestinationId) -> Result<Option<DestinationRow>, RepoError>;
    /// The copies of the versions not deleted that live (or wait) in `destination`.
    async fn copies(&self, destination: DestinationId) -> Result<Vec<CopyRow>, RepoError>;
}

// --- Recovery from the copies (SDD §16.2) -------------------------------------------------

/// One version as the catalog snapshot of a destination describes it
/// (`.arka/catalog.json`): everything `RebuildCatalog` needs for an encrypted copy, whose
/// manifest and index cannot be read without the password. Ids, sizes and hashes only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotEntry {
    /// The clear name (`<server>/<plan>/<version>.zip`).
    pub file: arka_domain::catalog::RepositoryPath,
    pub version_id: arka_domain::shared::VersionId,
    pub run_id: arka_domain::shared::RunId,
    pub plan_id: arka_domain::shared::PlanId,
    pub server_id: arka_domain::shared::ServerId,
    pub kind: arka_domain::tasks::SourceKind,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub original_size: ByteSize,
    /// Size and SHA-256 of the clear zip.
    pub stored_size: ByteSize,
    pub sha256: arka_domain::shared::Sha256,
    pub warnings: u32,
    /// The copy in this destination is encrypted with this key.
    pub key: Option<arka_domain::storage::KeyId>,
    /// Size and SHA-256 of the file in this destination (the encrypted one).
    pub copy_size: ByteSize,
    pub copy_sha256: arka_domain::shared::Sha256,
}

/// The format of `.arka/catalog.json`.
pub trait CatalogSnapshotCodec: Send + Sync {
    fn encode(&self, entries: &[SnapshotEntry]) -> Result<Vec<u8>, StoreError>;
    fn decode(&self, bytes: &[u8]) -> Result<Vec<SnapshotEntry>, StoreError>;
}

/// A repository of Arka found on a volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundRepository {
    /// Relative to the mount point (`""`: the volume root).
    pub root: String,
    /// It holds keys (`.arka/keys/identity.age`).
    pub encrypted: bool,
    /// It holds a configuration snapshot.
    pub has_config: bool,
}

/// Looks for repositories of Arka (`.arka-repository.json`) on a mounted volume (its root
/// and two levels below).
#[async_trait]
pub trait RepositoryFinder: Send + Sync {
    async fn find(&self, mount_point: &Path) -> Vec<FoundRepository>;
}

/// Finds nothing (tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoFinder;

#[async_trait]
impl RepositoryFinder for NoFinder {
    async fn find(&self, _mount_point: &Path) -> Vec<FoundRepository> {
        Vec::new()
    }
}

/// Why a compaction of a deduplicated repository is asked for (SDD §10.16).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactionReason {
    /// After a retention deleted versions: only if its garbage and its last compaction
    /// make it due.
    AfterRetention,
    /// The maximum space of the destination freed versions: right away.
    Quota,
    /// "Compactar ahora".
    Manual,
}

impl CompactionReason {
    /// Whether it runs whatever the garbage and the last compaction.
    #[must_use]
    pub const fn is_forced(self) -> bool {
        !matches!(self, Self::AfterRetention)
    }
}

/// Starts compactions in the background (the runtime holds the destination, the power
/// assertion and the cancellation).
pub trait CompactionTrigger: Send + Sync {
    fn compact(&self, destination: DestinationId, reason: CompactionReason);
}

/// No compactions (tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoCompaction;

impl CompactionTrigger for NoCompaction {
    fn compact(&self, _destination: DestinationId, _reason: CompactionReason) {}
}
