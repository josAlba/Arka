//! Ports of the Storage context (SDD §11.1): the destinations, their stores, the volumes of
//! this computer and the hooks the copy synchronizer and wave 2B-crypt plug into.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_domain::shared::{ByteSize, DestinationId};
use arka_domain::storage::{Destination, DestinationName, FileSystemKind, VolumeUuid};
use async_trait::async_trait;
use futures::stream::BoxStream;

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
    /// Forget the cached store (the destination changed or was removed).
    fn forget(&self, destination: DestinationId);
    /// Waits until no write to `destination` is in flight (`EjectDestination`).
    async fn wait_idle(&self, destination: DestinationId);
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
}

/// Wave 2B-crypt: encrypts the copy of a destination with `age` before it is delivered
/// (SDD §16.1). `None` when the destination keeps its copies in clear (every destination
/// until 2B-crypt). The pipeline and the synchronizer call it for every delivery.
#[async_trait]
pub trait CopyEncryptor: Send + Sync {
    async fn seal(
        &self,
        destination: &Destination,
        staged: &Path,
    ) -> Result<Option<SealedFile>, StoreError>;
}

/// No destination encrypts (wave 2B-dest).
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

/// `rm_destinations` and the copies of `rm_versions`.
#[async_trait]
pub trait DestinationReader: Send + Sync {
    async fn list(&self) -> Result<Vec<DestinationRow>, RepoError>;
    async fn get(&self, id: DestinationId) -> Result<Option<DestinationRow>, RepoError>;
    /// The copies of the versions not deleted that live (or wait) in `destination`.
    async fn copies(&self, destination: DestinationId) -> Result<Vec<CopyRow>, RepoError>;
}
