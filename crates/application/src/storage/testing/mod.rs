//! Fakes of the Storage ports, over the [`TestEnv`] of the application.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::missing_panics_doc)]

use arka_time::Timestamp;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{ByteSize, DestinationId, Sha256};
use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationName, FileSystemKind,
    RelativePath, THIS_MAC_DESTINATION, VolumeUuid,
};
use arka_domain::tasks::RepoSubdir;
use async_trait::async_trait;
use futures::io::{AsyncRead, Cursor};
use futures::stream::BoxStream;

use super::StorageContext;
use super::ports::{
    CopyRow, DeliveryObserver, DestinationReader, DestinationRepository, DestinationRow,
    DestinationStores, SyncTrigger, TransferRepository, TransferRuntime, VolumeEvent, VolumeInfo,
    VolumeKind, VolumeWatcher,
};
use crate::ports::{
    BrowseEntry, Delivery, DestinationStore, RepoError, RepositoryStatus, StoreError, StoredFile,
    Transfer, TransferContext,
};
use crate::space::testing::MemorySpaceWatches;
use crate::testing::{MemoryOutbox, MemoryStorage, TestEnv, lock};

/// `destinations`, with *Este Mac* from the start.
pub struct MemoryDestinations {
    items: Mutex<Vec<Destination>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryDestinations {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        let mac =
            Destination::this_mac(DestinationName::new("Este Mac").unwrap(), Timestamp::now());
        Self {
            items: Mutex::new(vec![Destination::restore(parts(&mac, 1))]),
            outbox,
        }
    }

    pub fn insert(&self, d: Destination) {
        let mut items = lock(&self.items);
        items.retain(|x| x.id() != d.id());
        items.push(Destination::restore(parts(&d, 1)));
    }

    #[must_use]
    pub fn get_now(&self, id: DestinationId) -> Destination {
        lock(&self.items)
            .iter()
            .find(|d| d.id() == id)
            .cloned()
            .unwrap()
    }
}

fn parts(d: &Destination, version: u64) -> arka_domain::storage::DestinationParts {
    arka_domain::storage::DestinationParts {
        id: d.id(),
        name: d.name().clone(),
        kind: d.kind(),
        location: d.location().clone(),
        encryption: d.encryption().cloned(),
        quota: d.quota().copied(),
        quota_exceeded: d.is_quota_exceeded(),
        status: d.status().clone(),
        enabled: d.is_enabled(),
        removed: d.is_removed(),
        version,
        bandwidth: d.bandwidth().cloned(),
    }
}

/// `destination_transfers` in memory.
pub struct MemoryTransfers {
    items: Mutex<Vec<arka_domain::storage::DestinationTransfer>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryTransfers {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::new(Vec::new()),
            outbox,
        }
    }

    #[must_use]
    pub fn all(&self) -> Vec<arka_domain::storage::DestinationTransfer> {
        lock(&self.items).clone()
    }
}

fn transfer_parts(
    t: &arka_domain::storage::DestinationTransfer,
    version: u64,
) -> arka_domain::storage::TransferParts {
    arka_domain::storage::TransferParts {
        id: t.id(),
        from: t.from(),
        to: t.to(),
        from_name: t.from_name().clone(),
        to_name: t.to_name().clone(),
        mode: t.mode(),
        scope: t.scope().clone(),
        retarget_plans: t.retarget_plans(),
        remove_source: t.remove_source(),
        state: t.state().clone(),
        progress: t.progress(),
        created_at: t.created_at(),
        finished_at: t.finished_at(),
        version,
    }
}

#[async_trait]
impl TransferRepository for MemoryTransfers {
    async fn get(
        &self,
        id: arka_domain::shared::TransferId,
    ) -> Result<Option<arka_domain::storage::DestinationTransfer>, RepoError> {
        Ok(lock(&self.items).iter().find(|t| t.id() == id).cloned())
    }

    async fn save(
        &self,
        transfer: &mut arka_domain::storage::DestinationTransfer,
    ) -> Result<(), RepoError> {
        self.outbox.push(transfer.pull_events());
        let mut items = lock(&self.items);
        let version = transfer.version() + 1;
        items.retain(|t| t.id() != transfer.id());
        let stored =
            arka_domain::storage::DestinationTransfer::restore(transfer_parts(transfer, version));
        items.push(stored.clone());
        *transfer = stored;
        Ok(())
    }

    async fn active(&self) -> Result<Vec<arka_domain::storage::DestinationTransfer>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|t| t.state().is_active())
            .cloned()
            .collect())
    }

    async fn recent(
        &self,
        limit: u32,
    ) -> Result<Vec<arka_domain::storage::DestinationTransfer>, RepoError> {
        let mut all = lock(&self.items).clone();
        all.sort_by_key(|t| std::cmp::Reverse(t.created_at()));
        all.truncate(limit as usize);
        Ok(all)
    }
}

/// Records the transfers submitted (the tests run them with the service).
#[derive(Default)]
pub struct RecordingTransferRuntime {
    pub submitted: Mutex<Vec<arka_domain::shared::TransferId>>,
    pub running: Mutex<Vec<arka_domain::shared::TransferId>>,
}

impl TransferRuntime for RecordingTransferRuntime {
    fn submit(&self, id: arka_domain::shared::TransferId) {
        lock(&self.submitted).push(id);
    }

    fn cancel(&self, id: arka_domain::shared::TransferId) -> bool {
        lock(&self.running).contains(&id)
    }
}

#[async_trait]
impl DestinationRepository for MemoryDestinations {
    async fn get(&self, id: DestinationId) -> Result<Option<Destination>, RepoError> {
        Ok(lock(&self.items).iter().find(|d| d.id() == id).cloned())
    }

    async fn list(&self) -> Result<Vec<Destination>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|d| !d.is_removed())
            .cloned()
            .collect())
    }

    async fn find_by_name(&self, name: &DestinationName) -> Result<Option<Destination>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|d| !d.is_removed() && d.name().key() == name.key())
            .cloned())
    }

    async fn save(&self, destination: &mut Destination) -> Result<(), RepoError> {
        let events = destination.pull_events();
        self.outbox.push(events);
        let mut items = lock(&self.items);
        let version = items
            .iter()
            .find(|d| d.id() == destination.id())
            .map_or(1, |d| d.version() + 1);
        items.retain(|d| d.id() != destination.id());
        items.push(Destination::restore(parts(destination, version)));
        Ok(())
    }
}

#[derive(Default)]
struct CopyState {
    files: BTreeMap<String, Vec<u8>>,
    unmounted: bool,
    fail: Option<StoreError>,
    fail_always: Option<StoreError>,
    orphans: Vec<String>,
    stores: usize,
    /// The next stored file reads back with another SHA-256.
    corrupt_next: bool,
    /// Fail after this many more successful stores (an interruption half-way).
    fail_after: Option<(usize, StoreError)>,
    /// Never deletable (a read-only source).
    refuse_deletes: bool,
    /// It answers, but no file can be read (a flaky network, a damaged disk).
    refuse_reads: bool,
}

/// A copy destination (pen drive, NAS, SFTP…) in memory. It reads the staged files of the
/// [`MemoryStorage`] (and the versions of *Este Mac*, when the synchronizer delivers from it).
pub struct FakeCopyStore {
    source: Arc<MemoryStorage>,
    root: PathBuf,
    file_system: Option<FileSystemKind>,
    local: bool,
    state: Mutex<CopyState>,
}

impl FakeCopyStore {
    #[must_use]
    pub fn new(source: Arc<MemoryStorage>, root: &str) -> Self {
        Self {
            source,
            root: PathBuf::from(root),
            file_system: None,
            local: true,
            state: Mutex::new(CopyState::default()),
        }
    }

    /// FAT32: files of 4 GiB or more are refused.
    #[must_use]
    pub const fn fat32(mut self) -> Self {
        self.file_system = Some(FileSystemKind::Fat32);
        self
    }

    /// Like an SFTP server: no `local_file`.
    #[must_use]
    pub const fn remote(mut self) -> Self {
        self.local = false;
        self
    }

    pub fn unplug(&self) {
        lock(&self.state).unmounted = true;
    }

    pub fn plug(&self) {
        lock(&self.state).unmounted = false;
    }

    pub fn fail_next(&self, e: StoreError) {
        lock(&self.state).fail = Some(e);
    }

    pub fn fail_always(&self, e: StoreError) {
        lock(&self.state).fail_always = Some(e);
    }

    /// The next file stored reads back with a different SHA-256 (a bad write).
    pub fn corrupt_next(&self) {
        lock(&self.state).corrupt_next = true;
    }

    /// After `n` more successful stores, every store fails with `e` (until `plug`/`heal`).
    pub fn fail_after(&self, n: usize, e: StoreError) {
        lock(&self.state).fail_after = Some((n, e));
    }

    /// Stops failing (`fail_after`, `fail_always`).
    pub fn heal(&self) {
        let mut state = lock(&self.state);
        state.fail_after = None;
        state.fail_always = None;
    }

    pub fn refuse_reads(&self, refuse: bool) {
        lock(&self.state).refuse_reads = refuse;
    }

    pub fn refuse_deletes(&self) {
        lock(&self.state).refuse_deletes = true;
    }

    /// The bytes of a stored file.
    #[must_use]
    pub fn file(&self, path: &str) -> Option<Vec<u8>> {
        lock(&self.state).files.get(path).cloned()
    }

    /// Puts a version file (as if a run had stored it there).
    pub fn put(&self, path: &str, bytes: Vec<u8>, sha: &str) {
        let mut state = lock(&self.state);
        state
            .files
            .insert(format!("{path}.sha256"), sha.as_bytes().to_vec());
        state.files.insert(path.to_owned(), bytes);
    }

    pub fn put_orphan(&self, path: &str) {
        lock(&self.state).orphans.push(path.to_owned());
    }

    #[must_use]
    pub fn orphans(&self) -> usize {
        lock(&self.state).orphans.len()
    }

    #[must_use]
    pub fn zips(&self) -> Vec<String> {
        lock(&self.state)
            .files
            .keys()
            .filter(|k| k.ends_with(".zip"))
            .cloned()
            .collect()
    }

    #[must_use]
    pub fn stores(&self) -> usize {
        lock(&self.state).stores
    }

    fn mounted(&self) -> Result<(), StoreError> {
        if lock(&self.state).unmounted {
            Err(StoreError::Unavailable(format!(
                "{} not mounted",
                self.root.display()
            )))
        } else {
            Ok(())
        }
    }

    /// Bytes of a staged file or of a version of *Este Mac* (read in place).
    fn read_source(&self, file: &Path) -> Option<Vec<u8>> {
        self.source.read_staged(file).or_else(|| {
            let relative = file.strip_prefix(self.source.root()).ok()?;
            self.source
                .file(&relative.to_string_lossy().replace('\\', "/"))
        })
    }
}

#[async_trait]
impl DestinationStore for FakeCopyStore {
    async fn status(&self) -> Result<RepositoryStatus, StoreError> {
        let unmounted = lock(&self.state).unmounted;
        Ok(RepositoryStatus {
            root: self.root.clone(),
            mounted: !unmounted,
            total: ByteSize::new(64_000_000_000),
            free: ByteSize::new(if unmounted { 0 } else { 32_000_000_000 }),
        })
    }

    async fn free_space(&self) -> Result<ByteSize, StoreError> {
        self.mounted()?;
        Ok(ByteSize::new(32_000_000_000))
    }

    async fn store(
        &self,
        file: &Path,
        target: &RepositoryPath,
        sha256: &Sha256,
        _delivery: Delivery,
        ctx: &TransferContext,
    ) -> Result<StoredFile, StoreError> {
        self.mounted()?;
        {
            let mut state = lock(&self.state);
            if let Some(e) = state.fail.take() {
                return Err(e);
            }
            if let Some(e) = state.fail_always.clone() {
                return Err(e);
            }
            if let Some((n, e)) = state.fail_after.clone() {
                if n == 0 {
                    return Err(e);
                }
                state.fail_after = Some((n - 1, e));
            }
        }
        let bytes = self
            .read_source(file)
            .ok_or_else(|| StoreError::NotFound(file.display().to_string()))?;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        if let Some(max) = self.file_system.and_then(FileSystemKind::max_file_size)
            && size > max
        {
            return Err(StoreError::TooLarge(format!("{size} bytes")));
        }
        let mut state = lock(&self.state);
        if state.files.contains_key(target.as_str()) {
            return Err(StoreError::Io(format!("{target} already exists")));
        }
        let recorded = if std::mem::take(&mut state.corrupt_next) {
            "f".repeat(64)
        } else {
            sha256.as_str().to_owned()
        };
        state
            .files
            .insert(format!("{target}.sha256"), recorded.into_bytes());
        state.files.insert(target.to_string(), bytes.clone());
        state.stores += 1;
        drop(state);
        // Visible where `local_file` points (a fake encryptor reads it from there).
        if self.local {
            self.source
                .insert_staged(&self.root.join(target.as_str()), bytes);
        }
        ctx.report(Transfer {
            bytes: size,
            items: 1,
            current_item: None,
        });
        Ok(StoredFile {
            path: target.clone(),
            size: ByteSize::new(size),
        })
    }

    async fn read_meta(&self, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
        self.mounted()?;
        Ok(lock(&self.state)
            .files
            .get(&format!("{}/{name}", crate::ports::META_DIR))
            .cloned())
    }

    async fn write_meta(&self, name: &str, bytes: Vec<u8>) -> Result<(), StoreError> {
        self.mounted()?;
        lock(&self.state)
            .files
            .insert(format!("{}/{name}", crate::ports::META_DIR), bytes);
        Ok(())
    }

    async fn delete(&self, path: &RepositoryPath) -> Result<(), StoreError> {
        self.mounted()?;
        let mut state = lock(&self.state);
        if state.refuse_deletes {
            return Err(StoreError::Denied(format!("{path}: read-only")));
        }
        state.files.remove(&format!("{path}.sha256"));
        state
            .files
            .remove(path.as_str())
            .map(drop)
            .ok_or_else(|| StoreError::NotFound(path.to_string()))
    }

    async fn exists(&self, path: &RepositoryPath) -> Result<bool, StoreError> {
        self.mounted()?;
        Ok(lock(&self.state).files.contains_key(path.as_str()))
    }

    async fn remove_orphans(&self, subdir: &RepoSubdir) -> Result<u32, StoreError> {
        self.mounted()?;
        let mut state = lock(&self.state);
        let before = state.orphans.len();
        let prefix = format!("{subdir}/");
        state.orphans.retain(|p| !p.starts_with(&prefix));
        Ok(u32::try_from(before - state.orphans.len()).unwrap_or(u32::MAX))
    }

    async fn store_index(
        &self,
        _file: &Path,
        _version: &RepositoryPath,
        _delivery: Delivery,
    ) -> Result<(), StoreError> {
        self.mounted()
    }

    async fn open(
        &self,
        path: &RepositoryPath,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.mounted()?;
        if lock(&self.state).refuse_reads {
            return Err(StoreError::Io(format!("{path}: read error")));
        }
        let bytes = lock(&self.state)
            .files
            .get(path.as_str())
            .cloned()
            .ok_or_else(|| StoreError::NotFound(path.to_string()))?;
        Ok(Box::new(Cursor::new(bytes)))
    }

    fn local_file(&self, path: &RepositoryPath) -> Option<PathBuf> {
        self.local.then(|| self.root.join(path.as_str()))
    }

    async fn browse(&self, dir: &str) -> Result<Vec<BrowseEntry>, StoreError> {
        self.mounted()?;
        Ok(vec![BrowseEntry {
            name: "Arka".into(),
            path: format!("{}/Arka", dir.trim_end_matches('/')),
            is_dir: true,
            size: None,
            is_repository: false,
        }])
    }

    fn file_system(&self) -> Option<FileSystemKind> {
        self.file_system
    }

    /// The SHA-256 the store recorded (a corrupt write records another one).
    async fn checksum(&self, path: &RepositoryPath) -> Result<Option<Sha256>, StoreError> {
        self.mounted()?;
        let state = lock(&self.state);
        if !state.files.contains_key(path.as_str()) {
            return Err(StoreError::NotFound(path.to_string()));
        }
        Ok(state
            .files
            .get(&format!("{path}.sha256"))
            .and_then(|b| Sha256::new(String::from_utf8_lossy(b)).ok()))
    }
}

/// The stores by destination (*Este Mac* = the [`MemoryStorage`] of the env).
pub struct FakeStores {
    this_mac: Arc<MemoryStorage>,
    stores: Mutex<HashMap<DestinationId, Arc<FakeCopyStore>>>,
    pub forgotten: AtomicUsize,
    pub idle_waits: AtomicUsize,
}

impl FakeStores {
    pub fn add(&self, id: DestinationId, store: Arc<FakeCopyStore>) {
        lock(&self.stores).insert(id, store);
    }
}

#[async_trait]
impl DestinationStores for FakeStores {
    async fn store(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn DestinationStore>, StoreError> {
        if destination.is_default() {
            return Ok(self.this_mac.clone());
        }
        lock(&self.stores)
            .get(&destination.id())
            .cloned()
            .map(|s| s as Arc<dyn DestinationStore>)
            .ok_or_else(|| StoreError::Unavailable(format!("no store for {}", destination.name())))
    }

    fn forget(&self, _destination: DestinationId) {
        self.forgotten.fetch_add(1, Ordering::SeqCst);
    }

    async fn wait_idle(&self, _destination: DestinationId) {
        self.idle_waits.fetch_add(1, Ordering::SeqCst);
    }
}

/// The volumes of the fake computer.
#[derive(Default)]
pub struct FakeVolumes {
    mounted: Mutex<Vec<VolumeInfo>>,
    pub ejected: Mutex<Vec<VolumeUuid>>,
}

impl FakeVolumes {
    pub fn mount(&self, v: VolumeInfo) {
        let mut m = lock(&self.mounted);
        m.retain(|x| x.uuid != v.uuid);
        m.push(v);
    }

    pub fn unmount(&self, uuid: &VolumeUuid) {
        lock(&self.mounted).retain(|x| x.uuid != *uuid);
    }
}

/// A pen drive mounted at `/Volumes/<name>`.
#[must_use]
pub fn usb_volume(uuid: &str, name: &str) -> VolumeInfo {
    VolumeInfo {
        uuid: VolumeUuid::new(uuid).unwrap(),
        name: name.to_owned(),
        mount_point: PathBuf::from(format!("/Volumes/{name}")),
        kind: VolumeKind::Removable,
        file_system: FileSystemKind::ExFat,
        total: ByteSize::new(64_000_000_000),
        free: ByteSize::new(32_000_000_000),
        read_only: false,
        is_system: false,
    }
}

#[async_trait]
impl VolumeWatcher for FakeVolumes {
    fn mounted(&self) -> Vec<VolumeInfo> {
        lock(&self.mounted).clone()
    }

    fn subscribe(&self) -> BoxStream<'static, VolumeEvent> {
        Box::pin(futures::stream::empty())
    }

    fn locate(&self, path: &Path) -> Option<VolumeInfo> {
        lock(&self.mounted)
            .iter()
            .filter(|v| path.starts_with(&v.mount_point))
            .max_by_key(|v| v.mount_point.components().count())
            .cloned()
    }

    async fn eject(&self, volume: &VolumeUuid) -> Result<(), StoreError> {
        lock(&self.ejected).push(volume.clone());
        self.unmount(volume);
        Ok(())
    }

    async fn refresh(&self) {}
}

/// `rm_destinations` computed from the write-side fakes.
pub struct FakeDestinationReader {
    destinations: Arc<MemoryDestinations>,
    env_versions: Arc<crate::testing::MemoryVersionRepository>,
    env_plans: Arc<crate::testing::MemoryPlanRepository>,
}

#[async_trait]
impl DestinationReader for FakeDestinationReader {
    async fn list(&self) -> Result<Vec<DestinationRow>, RepoError> {
        let plans = self.env_plans.all();
        let versions = self.env_versions.all();
        let mut out = Vec::new();
        for d in DestinationRepository::list(&*self.destinations).await? {
            let mut row = DestinationRow {
                destination: d.clone(),
                versions: 0,
                used_bytes: 0,
                pending: 0,
                failed: 0,
                last_delivery_at: None,
                plans: 0,
                primary_of: 0,
            };
            for p in plans.iter().filter(|p| !p.is_deleted()) {
                if let Some(t) = p.targets().get(d.id()) {
                    row.plans += 1;
                    if t.is_primary() {
                        row.primary_of += 1;
                    }
                }
            }
            for v in versions.iter().filter(|v| !v.status().is_deleted()) {
                if let Some(c) = v.copy(d.id()) {
                    match c.state().as_str() {
                        "available" => {
                            row.versions += 1;
                            row.used_bytes += c.stored_size().map_or(0, ByteSize::bytes);
                            row.last_delivery_at = row.last_delivery_at.max(c.stored_at());
                        }
                        "pending" => row.pending += 1,
                        "failed" => row.failed += 1,
                        _ => {}
                    }
                }
            }
            out.push(row);
        }
        Ok(out)
    }

    async fn get(&self, id: DestinationId) -> Result<Option<DestinationRow>, RepoError> {
        Ok(self
            .list()
            .await?
            .into_iter()
            .find(|r| r.destination.id() == id))
    }

    async fn copies(&self, destination: DestinationId) -> Result<Vec<CopyRow>, RepoError> {
        let plans = self.env_plans.all();
        Ok(self
            .env_versions
            .all()
            .iter()
            .filter(|v| !v.status().is_deleted())
            .filter_map(|v| {
                let c = v.copy(destination)?;
                let plan = plans.iter().find(|p| p.id() == v.plan_id());
                Some(CopyRow {
                    version_id: v.id(),
                    plan_id: v.plan_id(),
                    plan_name: plan.map_or_else(String::new, |p| p.name().as_str().to_owned()),
                    server_name: String::new(),
                    created_at: v.created_at(),
                    file: v.file().to_string(),
                    role: c.role(),
                    state: c.state().as_str().to_owned(),
                    bytes: c.stored_size().unwrap_or(v.stored_size()).bytes(),
                    pending_since: c.pending_since(),
                    message: match c.state() {
                        arka_domain::catalog::CopyState::Failed { message, .. } => {
                            Some(message.clone())
                        }
                        _ => None,
                    },
                })
            })
            .collect())
    }
}

/// Counts the pokes to the synchronizer.
#[derive(Default)]
pub struct RecordingSync {
    pub pokes: Mutex<Vec<Option<DestinationId>>>,
}

impl SyncTrigger for RecordingSync {
    fn deliver_now(&self, destination: Option<DestinationId>) {
        lock(&self.pokes).push(destination);
    }
}

/// Records the compactions asked for.
#[derive(Default)]
pub struct RecordingCompaction {
    pub requests: Mutex<Vec<(DestinationId, super::ports::CompactionReason)>>,
}

impl super::ports::CompactionTrigger for RecordingCompaction {
    fn compact(&self, destination: DestinationId, reason: super::ports::CompactionReason) {
        lock(&self.requests).push((destination, reason));
    }
}

/// Records the deliveries.
#[derive(Default)]
pub struct RecordingObserver {
    pub delivered: Mutex<Vec<DestinationId>>,
}

impl DeliveryObserver for RecordingObserver {
    fn delivered(&self, destination: DestinationId) {
        lock(&self.delivered).push(destination);
    }
}

/// Every Storage fake, built over a [`TestEnv`].
pub struct StorageFakes {
    pub destinations: Arc<MemoryDestinations>,
    pub stores: Arc<FakeStores>,
    pub volumes: Arc<FakeVolumes>,
    pub sync: Arc<RecordingSync>,
    pub observer: Arc<RecordingObserver>,
    pub space: Arc<MemorySpaceWatches>,
    pub transfers: Arc<MemoryTransfers>,
    pub transfer_runtime: Arc<RecordingTransferRuntime>,
    pub compaction: Arc<RecordingCompaction>,
    pub ctx: StorageContext,
}

impl StorageFakes {
    #[must_use]
    pub fn new(env: &TestEnv) -> Self {
        let destinations = Arc::new(MemoryDestinations::new(env.outbox.clone()));
        let stores = Arc::new(FakeStores {
            this_mac: env.store.clone(),
            stores: Mutex::new(HashMap::new()),
            forgotten: AtomicUsize::new(0),
            idle_waits: AtomicUsize::new(0),
        });
        let volumes = Arc::new(FakeVolumes::default());
        let sync = Arc::new(RecordingSync::default());
        let observer = Arc::new(RecordingObserver::default());
        let space = Arc::new(MemorySpaceWatches::default());
        let transfers = Arc::new(MemoryTransfers::new(env.outbox.clone()));
        let transfer_runtime = Arc::new(RecordingTransferRuntime::default());
        let compaction = Arc::new(RecordingCompaction::default());
        let reader = Arc::new(FakeDestinationReader {
            destinations: destinations.clone(),
            env_versions: env.versions.clone(),
            env_plans: env.plans.clone(),
        });
        let encryptor: Arc<dyn super::crypto::Encryptor> =
            Arc::new(FakeEncryptor::new(env.store.clone()));
        let ctx = StorageContext {
            destinations: destinations.clone(),
            stores: stores.clone(),
            volumes: volumes.clone(),
            reader,
            space: space.clone(),
            plans: env.plans.clone(),
            servers: env.servers.clone(),
            versions: env.versions.clone(),
            outbox: env.outbox.clone(),
            secrets: env.secrets.clone(),
            staging: env.store.clone(),
            this_mac: env.store.clone(),
            encryptor: Arc::new(super::ports::SealingCopies::new(encryptor.clone())),
            keys: Arc::new(super::crypto::DestinationKeys::new(
                encryptor.clone(),
                env.secrets.clone(),
                env.clock.clone(),
            )),
            stats: Arc::new(super::ports::NoStats),
            probe: Arc::new(super::ports::NoProbe),
            sync: sync.clone(),
            observer: observer.clone(),
            clock: env.clock.clone(),
            connectors: env.ctx.connectors.clone(),
            calendar: env.ctx.calendar.clone(),
            transfers: transfers.clone(),
            transfer_runtime: transfer_runtime.clone(),
            repositories: Arc::new(super::dedup::NoDedupRepositories),
            compaction: compaction.clone(),
        };
        Self {
            destinations,
            stores,
            volumes,
            sync,
            observer,
            space,
            transfers,
            transfer_runtime,
            compaction,
            ctx,
        }
    }

    /// A pen drive destination (volume `uuid`), with its store; mounted.
    pub fn seed_usb(
        &self,
        env: &TestEnv,
        name: &str,
        uuid: &str,
    ) -> (Destination, Arc<FakeCopyStore>) {
        let store = Arc::new(FakeCopyStore::new(
            env.store.clone(),
            &format!("/Volumes/{name}/Arka"),
        ));
        self.seed_with(name, uuid, DestinationKind::UsbStick, store)
    }

    pub fn seed_with(
        &self,
        name: &str,
        uuid: &str,
        kind: DestinationKind,
        store: Arc<FakeCopyStore>,
    ) -> (Destination, Arc<FakeCopyStore>) {
        let mut d = Destination::add(
            DestinationId::new(),
            DestinationName::new(name).unwrap(),
            kind,
            DestinationLocation::Volume {
                volume: VolumeUuid::new(uuid).unwrap(),
                root: RelativePath::new("Arka").unwrap(),
                share: None,
            },
            Timestamp::now(),
        )
        .unwrap();
        d.mark_connected(Timestamp::now()).unwrap();
        d.pull_events();
        self.destinations.insert(d.clone());
        self.stores.add(d.id(), store.clone());
        self.volumes.mount(usb_volume(uuid, name));
        (d, store)
    }

    #[must_use]
    pub fn this_mac(&self) -> DestinationId {
        THIS_MAC_DESTINATION
    }

    /// The command bus with the Storage handlers.
    #[must_use]
    pub fn commands(&self, env: &TestEnv) -> crate::bus::CommandBus {
        let builder = crate::commands::register_all(
            crate::bus::CommandBus::builder_without_transactions(),
            &env.ctx,
        );
        super::register_commands(builder, &self.ctx, env.settings.clone()).build()
    }

    #[must_use]
    pub fn queries(&self, env: &TestEnv) -> crate::bus::QueryBus {
        let builder = crate::queries::register_all(crate::bus::QueryBus::builder(), &env.ctx);
        super::register_queries(builder, &self.ctx).build()
    }
}

/// A deterministic stand-in for `age` over the in-memory staging area: identities are
/// `FAKE<n>` lines, sealing prefixes the passphrase, encrypting prefixes the recipient. Good
/// enough to test the handlers (the real `age` is tested in the infrastructure).
pub struct FakeEncryptor {
    storage: Arc<MemoryStorage>,
    next: AtomicUsize,
}

impl FakeEncryptor {
    #[must_use]
    pub fn new(storage: Arc<MemoryStorage>) -> Self {
        Self {
            storage,
            next: AtomicUsize::new(1),
        }
    }

    fn recipient(n: &str) -> arka_domain::storage::AgeRecipient {
        arka_domain::storage::AgeRecipient::new(format!("age1fake{n:0>16}")).unwrap()
    }

    fn sha(bytes: &[u8]) -> Sha256 {
        crate::testing::fake_sha256(bytes)
    }

    fn seal(to: &arka_domain::storage::AgeRecipient, bytes: &[u8]) -> Vec<u8> {
        let mut out = format!("SEALED-TO:{}\n", to.as_str()).into_bytes();
        out.extend_from_slice(bytes);
        out
    }

    fn open(
        identity: &super::crypto::UnlockedIdentity,
        bytes: &[u8],
    ) -> Result<Vec<u8>, super::crypto::CryptoError> {
        use secrecy::ExposeSecret;
        let text = String::from_utf8_lossy(bytes);
        let (head, _) = text
            .split_once('\n')
            .ok_or_else(|| super::crypto::CryptoError::Malformed("no header".into()))?;
        let recipient = head
            .strip_prefix("SEALED-TO:")
            .ok_or_else(|| super::crypto::CryptoError::Malformed("not sealed".into()))?;
        let known = identity
            .secret()
            .expose_secret()
            .lines()
            .filter_map(|l| l.strip_prefix("FAKE"))
            .any(|n| Self::recipient(n).as_str() == recipient);
        if !known {
            return Err(super::crypto::CryptoError::Malformed(
                "no identity matched".into(),
            ));
        }
        Ok(bytes.get(head.len() + 1..).unwrap_or_default().to_vec())
    }
}

#[async_trait]
impl super::crypto::Encryptor for FakeEncryptor {
    fn recovery_key(&self) -> secrecy::SecretString {
        let words: Vec<String> = (1..=24).map(|i| format!("word{i:02}")).collect();
        secrecy::SecretString::from(words.join(" "))
    }

    fn normalize_recovery_key(
        &self,
        raw: &secrecy::SecretString,
    ) -> Result<secrecy::SecretString, super::crypto::CryptoError> {
        use secrecy::ExposeSecret;
        let words: Vec<String> = raw
            .expose_secret()
            .split_whitespace()
            .map(str::to_lowercase)
            .collect();
        if words.len() != 24 || !words.iter().all(|w| w.starts_with("word")) {
            return Err(super::crypto::CryptoError::InvalidRecoveryKey);
        }
        Ok(secrecy::SecretString::from(words.join(" ")))
    }

    fn random_secret(&self) -> secrecy::SecretString {
        secrecy::SecretString::from("random-secret".to_owned())
    }

    async fn new_key(&self) -> Result<super::crypto::NewKey, super::crypto::CryptoError> {
        let n = self.next.fetch_add(1, Ordering::SeqCst).to_string();
        Ok(super::crypto::NewKey {
            recipient: Self::recipient(&n),
            key: arka_domain::storage::KeyId::new(format!("k{n}")).unwrap(),
            identity: super::crypto::UnlockedIdentity::new(secrecy::SecretString::from(format!(
                "FAKE{n}"
            ))),
        })
    }

    fn keys_of(
        &self,
        identity: &super::crypto::UnlockedIdentity,
    ) -> Result<
        Vec<(
            arka_domain::storage::KeyId,
            arka_domain::storage::AgeRecipient,
        )>,
        super::crypto::CryptoError,
    > {
        use secrecy::ExposeSecret;
        Ok(identity
            .secret()
            .expose_secret()
            .lines()
            .filter_map(|l| l.strip_prefix("FAKE"))
            .map(|n| {
                (
                    arka_domain::storage::KeyId::new(format!("k{n}")).unwrap(),
                    Self::recipient(n),
                )
            })
            .collect())
    }

    fn combine(
        &self,
        newest: &super::crypto::UnlockedIdentity,
        older: &super::crypto::UnlockedIdentity,
    ) -> super::crypto::UnlockedIdentity {
        use secrecy::ExposeSecret;
        let mut lines: Vec<String> = Vec::new();
        for l in newest
            .secret()
            .expose_secret()
            .lines()
            .chain(older.secret().expose_secret().lines())
        {
            if !lines.iter().any(|x| x == l) {
                lines.push(l.to_owned());
            }
        }
        super::crypto::UnlockedIdentity::new(secrecy::SecretString::from(lines.join("\n")))
    }

    async fn seal_identity(
        &self,
        identity: &super::crypto::UnlockedIdentity,
        passphrase: &secrecy::SecretString,
    ) -> Result<Vec<u8>, super::crypto::CryptoError> {
        use secrecy::ExposeSecret;
        Ok(format!(
            "PASS:{}\n{}",
            passphrase.expose_secret(),
            identity.secret().expose_secret()
        )
        .into_bytes())
    }

    async fn open_identity(
        &self,
        sealed: &[u8],
        passphrase: &secrecy::SecretString,
    ) -> Result<super::crypto::UnlockedIdentity, super::crypto::CryptoError> {
        use secrecy::ExposeSecret;
        let text = String::from_utf8_lossy(sealed);
        let (head, rest) = text
            .split_once('\n')
            .ok_or_else(|| super::crypto::CryptoError::Malformed("sealed".into()))?;
        if head != format!("PASS:{}", passphrase.expose_secret()) {
            return Err(super::crypto::CryptoError::WrongPassword);
        }
        Ok(super::crypto::UnlockedIdentity::new(
            secrecy::SecretString::from(rest.to_owned()),
        ))
    }

    async fn encrypt_file(
        &self,
        to: &arka_domain::storage::AgeRecipient,
        input: &Path,
        output: &Path,
    ) -> Result<Sha256, super::crypto::CryptoError> {
        let bytes = self
            .storage
            .read_staged(input)
            .ok_or_else(|| super::crypto::CryptoError::Io(input.display().to_string()))?;
        let sealed = Self::seal(to, &bytes);
        let sha = Self::sha(&sealed);
        self.storage.insert_staged(output, sealed);
        Ok(sha)
    }

    async fn decrypt_file(
        &self,
        with: &super::crypto::UnlockedIdentity,
        input: &Path,
        output: &Path,
    ) -> Result<Sha256, super::crypto::CryptoError> {
        let bytes = self
            .storage
            .read_staged(input)
            .ok_or_else(|| super::crypto::CryptoError::Io(input.display().to_string()))?;
        let plain = Self::open(with, &bytes)?;
        let sha = Self::sha(&plain);
        self.storage.insert_staged(output, plain);
        Ok(sha)
    }

    async fn encrypt_bytes(
        &self,
        to: &arka_domain::storage::AgeRecipient,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, super::crypto::CryptoError> {
        Ok(Self::seal(to, &bytes))
    }

    async fn decrypt_bytes(
        &self,
        with: &super::crypto::UnlockedIdentity,
        bytes: Vec<u8>,
    ) -> Result<Vec<u8>, super::crypto::CryptoError> {
        Self::open(with, &bytes)
    }

    fn meta_mac_keys(
        &self,
        identity: &super::crypto::UnlockedIdentity,
    ) -> Vec<super::crypto::MetaMacKey> {
        use secrecy::ExposeSecret;
        identity
            .secret()
            .expose_secret()
            .lines()
            .filter_map(|l| l.strip_prefix("FAKE"))
            .map(|n| super::crypto::MetaMacKey::new(secrecy::SecretString::from(format!("mac{n}"))))
            .collect()
    }

    fn meta_mac(&self, key: &super::crypto::MetaMacKey, name: &str, bytes: &[u8]) -> String {
        use secrecy::ExposeSecret;
        // Not a MAC, but it changes with the key, the name and every byte.
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in key
            .secret()
            .expose_secret()
            .bytes()
            .chain([0])
            .chain(name.bytes())
            .chain([0])
            .chain(bytes.iter().copied())
        {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
        format!("{h:016x}")
    }

    fn verify_meta_mac(
        &self,
        identity: &super::crypto::UnlockedIdentity,
        name: &str,
        bytes: &[u8],
        mac: &[u8],
    ) -> bool {
        let mac = String::from_utf8_lossy(mac);
        self.meta_mac_keys(identity)
            .iter()
            .any(|k| self.meta_mac(k, name, bytes) == mac.trim())
    }
}
