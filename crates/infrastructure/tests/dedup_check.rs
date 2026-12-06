//! The checks and the repair of a deduplicated repository (ADR-013 §7, SDD §10.8) through
//! [`DedupService`], on volumes of this computer: the rotating sample of the periodic
//! verification reads every pack in N passes (a byte flipped in each one is found once,
//! one per pass); a truncated pack damages only the trees that use its chunks, and the
//! next write of the plan stores them again (the old version reads whole again); "Reparar"
//! copies the lost chunks of a destination from another one that has them; and without
//! the password a destination that encrypts is still checked by the SHA-256 of its packs.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_time::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_application::ports::{
    ArchiveEntryKind, DestinationStore, IndexBackup, IndexFile, IndexFileKind, IndexFileStatus,
    IndexMeta, StoreError, TransferContext,
};
use arka_application::storage::crypto::{Credential, DestinationKeys, Encryptor, IDENTITY_FILE};
use arka_application::storage::dedup::{
    DedupRepositories, DedupWriteRequest, PackSample, ReplicateError, ReplicateRequest,
    ReplicatedCopy, TargetLock, TreeHealth,
};
use arka_application::storage::objects::{LockOwner, RepositoryObjects};
use arka_application::storage::ports::{DestinationStores, VolumeKind};
use arka_application::testing::MemorySecretStore;
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{DestinationId, PlanId, RunId, Sha256, VersionId};
use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationName, RelativePath, VolumeUuid,
};
use arka_infrastructure::dedup::{DedupService, DedupServiceDeps, KeychainDedupKeys};
use arka_infrastructure::destinations::{DestinationRegistry, ObjectLocks, StaticVolumeWatcher};
use arka_infrastructure::encryption::AgeEncryptor;
use arka_infrastructure::repository::{LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::scheduling::DestinationLocks;
use arka_infrastructure::system::SystemClock;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncReadExt};
use secrecy::SecretString;
use tokio_util::sync::CancellationToken;

const PASSWORD: &str = "una contraseña larga de pruebas";
const SECRET_NAME: &str = "nominas-confidenciales.txt";

// --- The installation and its destinations ---------------------------------------------------

/// The destinations of the registry, with the objects of some of them replaced.
struct Stores {
    registry: Arc<DestinationRegistry>,
    objects: Mutex<HashMap<DestinationId, Arc<dyn RepositoryObjects>>>,
}

#[async_trait]
impl DestinationStores for Stores {
    async fn store(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn DestinationStore>, StoreError> {
        self.registry.store(destination).await
    }
    fn forget(&self, destination: DestinationId) {
        self.registry.forget(destination);
    }
    async fn wait_idle(&self, destination: DestinationId) {
        self.registry.wait_idle(destination).await;
    }
    async fn objects(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn RepositoryObjects>, StoreError> {
        let replaced = self.objects.lock().unwrap().get(&destination.id()).cloned();
        match replaced {
            Some(objects) => Ok(objects),
            None => self.registry.objects(destination).await,
        }
    }
}

struct Env {
    dir: tempfile::TempDir,
    watcher: Arc<StaticVolumeWatcher>,
    stores: Arc<Stores>,
    service: DedupService,
    keys: Arc<DestinationKeys>,
    encryptor: Arc<AgeEncryptor>,
    this_mac: Destination,
}

fn env() -> Env {
    let dir = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(dir.path().join("ArkaBackups")).with_staging(dir.path().join("staging")),
    ));
    let watcher = Arc::new(StaticVolumeWatcher::new());
    let secrets = Arc::new(MemorySecretStore::default());
    let registry = Arc::new(DestinationRegistry::new(
        Arc::new(VolumeDestination::new(storage)),
        watcher.clone(),
        secrets.clone(),
    ));
    let stores = Arc::new(Stores {
        registry,
        objects: Mutex::new(HashMap::new()),
    });
    let encryptor = Arc::new(AgeEncryptor::with_work_factor(2));
    let keys = Arc::new(DestinationKeys::new(
        encryptor.clone(),
        secrets.clone(),
        Arc::new(SystemClock),
    ));
    let service = DedupService::new(DedupServiceDeps {
        stores: stores.clone(),
        destination_locks: Arc::new(DestinationLocks::default()),
        repository_locks: Arc::new(ObjectLocks),
        owner: LockOwner {
            install_id: "test-install".into(),
            host: "Mac de pruebas".into(),
        },
        cache_root: dir.path().join("dedup"),
        keys: Arc::new(KeychainDedupKeys::new(secrets)),
        destination_keys: Some(keys.clone()),
        clock: Arc::new(SystemClock),
    });
    let this_mac =
        Destination::this_mac(DestinationName::new("Este Mac").unwrap(), Timestamp::now());
    Env {
        dir,
        watcher,
        stores,
        service,
        keys,
        encryptor,
        this_mac,
    }
}

impl Env {
    /// A pen drive (a folder behind the volume watcher), mounted.
    fn pen_drive(&self, name: &str) -> (Destination, PathBuf) {
        let mount = self.dir.path().join("Volumes").join(name);
        std::fs::create_dir_all(&mount).unwrap();
        self.watcher
            .mount(StaticVolumeWatcher::volume(name, name, &mount, VolumeKind::Removable).unwrap());
        let mut d = Destination::add(
            DestinationId::new(),
            DestinationName::new(name).unwrap(),
            DestinationKind::UsbStick,
            DestinationLocation::Volume {
                volume: VolumeUuid::new(name).unwrap(),
                root: RelativePath::new("Arka").unwrap(),
                share: None,
            },
            Timestamp::now(),
        )
        .unwrap();
        d.mark_connected(Timestamp::now()).unwrap();
        d.pull_events();
        (d, mount.join("Arka"))
    }

    /// A pen drive that encrypts (its identity sealed with [`PASSWORD`] in it).
    async fn encrypted_pen_drive(&self, name: &str) -> (Destination, PathBuf) {
        let (mut d, root) = self.pen_drive(name);
        let key = self.encryptor.new_key().await.unwrap();
        d.enable_encryption(
            key.recipient.clone(),
            key.key.clone(),
            Vec::new(),
            Timestamp::now(),
        )
        .unwrap();
        d.pull_events();
        let store = self.stores.store(&d).await.unwrap();
        let sealed = self
            .encryptor
            .seal_identity(&key.identity, &SecretString::from(PASSWORD))
            .await
            .unwrap();
        store.write_meta(IDENTITY_FILE, sealed).await.unwrap();
        (d, root)
    }

    async fn unlock(&self, d: &Destination) {
        let store = self.stores.store(d).await.unwrap();
        self.keys
            .unlock(
                d,
                &*store,
                &Credential::Password(SecretString::from(PASSWORD)),
                false,
            )
            .await
            .unwrap();
    }
}

// --- Versions ---------------------------------------------------------------------------------

fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        out.extend_from_slice(&(z ^ (z >> 31)).to_le_bytes());
    }
    out.truncate(len);
    out
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

type Files = BTreeMap<String, Vec<u8>>;

fn source(big: usize) -> Files {
    let mut files = BTreeMap::new();
    files.insert("big.bin".to_owned(), noise(3, big));
    files.insert("a.txt".to_owned(), b"hola".to_vec());
    files.insert(format!("rrhh/{SECRET_NAME}"), noise(5, 300_000));
    files.insert("dir/b.bin".to_owned(), noise(9, 700_000));
    files.insert("dir/empty".to_owned(), Vec::new());
    files
}

/// A version written to *Este Mac*.
#[derive(Clone)]
struct Version {
    id: VersionId,
    plan: PlanId,
    tree: RepositoryPath,
    sha256: Sha256,
}

async fn write(e: &Env, plan: PlanId, files: &Files, previous: Option<&Version>) -> Version {
    let run = RunId::new();
    let mut writer = e
        .service
        .begin_write(
            &e.this_mac,
            DedupWriteRequest {
                run,
                plan,
                previous: previous.map(|v| (v.id, v.tree.clone())),
                staging: e.dir.path().join("staging").join(run.to_string()),
                cancel: CancellationToken::new(),
            },
        )
        .await
        .unwrap();
    for (path, bytes) in files {
        let mut row = IndexFile::new(path, IndexFileKind::File, IndexFileStatus::Stored);
        row.size = bytes.len() as u64;
        row.mtime = Some(Timestamp::now() - SignedDuration::from_hours(1));
        let data: Box<dyn AsyncRead + Unpin + Send> =
            Box::new(futures::io::Cursor::new(bytes.clone()));
        writer.add_file(row, None, data, &ctx()).await.unwrap();
    }
    writer.finish_packs(&ctx()).await.unwrap();
    writer.verify().await.unwrap();
    let id = VersionId::new();
    let tree = RepositoryPath::new(format!(
        "web-01/files-www/{}.tree.zst",
        uuid::Uuid::now_v7()
    ))
    .unwrap();
    let meta = IndexMeta {
        backup: IndexBackup {
            version_id: id.to_string(),
            run_id: run.to_string(),
            created_at: Some(Timestamp::now()),
            kind: "files".into(),
            format_version: 3,
            ..IndexBackup::default()
        },
        ..IndexMeta::default()
    };
    let committed = writer.commit(meta, &tree, &ctx()).await.unwrap();
    Version {
        id,
        plan,
        tree,
        sha256: committed.sha256,
    }
}

fn request(v: &Version) -> ReplicateRequest {
    ReplicateRequest {
        plan: v.plan,
        tree: v.tree.clone(),
        sha256: v.sha256.clone(),
        lock: TargetLock::Wait(Duration::from_secs(5)),
    }
}

async fn replicate(
    e: &Env,
    from: &Destination,
    to: &Destination,
    v: &Version,
) -> Result<ReplicatedCopy, ReplicateError> {
    e.service.replicate(from, to, request(v), &ctx()).await
}

/// Every file of the version as read from `d` (the tree as it is stored there).
async fn read_back(e: &Env, d: &Destination, file: &RepositoryPath, v: &Version) -> Files {
    let entries = e
        .service
        .open_version(d, file, &v.sha256, &ctx())
        .await
        .unwrap();
    let mut out = BTreeMap::new();
    for (i, entry) in entries.entries().iter().enumerate() {
        if entry.kind != ArchiveEntryKind::File {
            continue;
        }
        let mut reader = entries.read(i).await.unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        out.insert(entry.path.strip_prefix("files/").unwrap().to_owned(), bytes);
    }
    out
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out.sort();
    out
}

// --- Tests ------------------------------------------------------------------------------------

/// Every pack file of a repository on a volume.
fn pack_files(root: &Path) -> Vec<PathBuf> {
    files_under(&root.join(".arka/dedup/packs"))
}

fn this_mac_root(e: &Env) -> PathBuf {
    e.dir.path().join("ArkaBackups")
}

/// Flips one byte in the middle of a file (its size does not change).
fn flip(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0xff;
    std::fs::write(path, bytes).unwrap();
}

/// Small versions, each with new content: one pack each.
fn tiny(seed: u64) -> Files {
    let mut files = BTreeMap::new();
    files.insert(format!("f{seed}.bin"), noise(seed, 200_000));
    files
}

async fn health(e: &Env, d: &Destination, v: &Version) -> TreeHealth {
    e.service
        .verify_tree(d, &v.tree, &v.sha256, &ctx())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rotation_reads_every_pack_in_n_passes() {
    let e = env();
    let root = this_mac_root(&e);
    let plan = PlanId::new();
    let mut previous = None;
    for seed in 1..=4 {
        let mut files = previous
            .as_ref()
            .map_or_else(Files::new, |(f, _): &(Files, Version)| f.clone());
        files.extend(tiny(seed));
        let v = write(&e, plan, &files, previous.as_ref().map(|(_, v)| v)).await;
        previous = Some((files, v));
    }
    let packs = pack_files(&root);
    assert_eq!(packs.len(), 4, "one pack per write: {packs:?}");
    let sample = PackSample {
        share_percent: 25,
        min_bytes: 0,
    };

    // Healthy: each pass reads one pack (25 %); four passes are a whole cycle.
    let mut cycles = 0;
    for _ in 0..4 {
        let check = e
            .service
            .check_packs(&e.this_mac, sample, &ctx())
            .await
            .unwrap()
            .unwrap();
        assert_eq!((check.packs, check.checked), (4, 1), "{check:?}");
        assert!(check.deep && check.damaged.is_empty() && check.lost_chunks == 0);
        cycles += u32::from(check.cycle_complete);
    }
    assert_eq!(cycles, 1, "one whole cycle in four passes");

    // A byte flipped in every pack (same sizes: only reading them finds it): one more pack
    // found in each pass, never the same one, every one after four passes.
    for pack in &packs {
        flip(pack);
    }
    let mut found = HashSet::new();
    for pass in 1..=4 {
        let check = e
            .service
            .check_packs(&e.this_mac, sample, &ctx())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(check.damaged.len(), 1, "pass {pass}: {check:?}");
        assert!(found.insert(check.damaged[0]), "pass {pass}: read twice");
        assert_eq!(check.still_damaged, pass - 1);
        assert!(!check.damaged_trees.is_empty());
    }
    assert_eq!(found.len(), 4);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_truncated_pack_damages_only_its_trees_and_the_next_write_repairs_it() {
    let e = env();
    let root = this_mac_root(&e);
    let plan = PlanId::new();
    let v1_files = source(3 * 1024 * 1024);
    let v1 = write(&e, plan, &v1_files, None).await;
    let before: HashSet<PathBuf> = pack_files(&root).into_iter().collect();
    let mut v2_files = v1_files.clone();
    v2_files.insert("nuevo.bin".into(), noise(77, 900_000));
    let v2 = write(&e, plan, &v2_files, Some(&v1)).await;
    let new: Vec<PathBuf> = pack_files(&root)
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    assert_eq!(new.len(), 1, "the new file went to one new pack");
    let len = std::fs::metadata(&new[0]).unwrap().len();
    std::fs::File::options()
        .write(true)
        .open(&new[0])
        .unwrap()
        .set_len(len / 2)
        .unwrap();

    // The check finds it from the listing (its size), without reading a byte of it.
    let check = e
        .service
        .check_packs(&e.this_mac, PackSample::default(), &ctx())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(check.damaged.len(), 1, "{check:?}");
    assert!(check.lost_chunks >= 1);
    assert_eq!(check.damaged_trees, vec![v2.tree.as_str().to_owned()]);
    assert_eq!(health(&e, &e.this_mac, &v1).await, TreeHealth::Intact);
    assert!(matches!(
        health(&e, &e.this_mac, &v2).await,
        TreeHealth::Damaged { lost_chunks } if lost_chunks >= 1
    ));
    // A second check does not report it again.
    let again = e
        .service
        .check_packs(&e.this_mac, PackSample::default(), &ctx())
        .await
        .unwrap()
        .unwrap();
    assert!(
        again.damaged.is_empty() && again.still_damaged == 1,
        "{again:?}"
    );

    // Self-repair: the next write reads the file again and stores its chunks anew.
    let v3 = write(&e, plan, &v2_files, Some(&v2)).await;
    assert_eq!(health(&e, &e.this_mac, &v2).await, TreeHealth::Intact);
    assert_eq!(health(&e, &e.this_mac, &v3).await, TreeHealth::Intact);
    assert_eq!(read_back(&e, &e.this_mac, &v2.tree, &v2).await, v2_files);
    assert_eq!(read_back(&e, &e.this_mac, &v1.tree, &v1).await, v1_files);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn repair_copies_the_lost_chunks_from_another_destination() {
    let e = env();
    let root = this_mac_root(&e);
    let (usb, _) = e.pen_drive("PENDRIVE");
    let plan = PlanId::new();
    let files = source(3 * 1024 * 1024);
    let v = write(&e, plan, &files, None).await;
    replicate(&e, &e.this_mac, &usb, &v).await.unwrap();
    // Every pack of *Este Mac* gone (a disk that lost files).
    for pack in pack_files(&root) {
        std::fs::remove_file(pack).unwrap();
    }
    let check = e
        .service
        .check_packs(&e.this_mac, PackSample::default(), &ctx())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !check.damaged.is_empty() && check.lost_chunks > 0,
        "{check:?}"
    );
    assert!(matches!(
        health(&e, &e.this_mac, &v).await,
        TreeHealth::Damaged { .. }
    ));

    // Nothing to repair from: the pen drive is not given.
    let none = e.service.repair(&e.this_mac, &[], &ctx()).await.unwrap();
    assert_eq!(none.repaired_chunks, 0);
    assert_eq!(none.still_lost(), check.lost_chunks);

    let repaired = e
        .service
        .repair(&e.this_mac, std::slice::from_ref(&usb), &ctx())
        .await
        .unwrap();
    assert_eq!(repaired.lost_chunks, check.lost_chunks);
    assert_eq!(repaired.repaired_chunks, check.lost_chunks, "{repaired:?}");
    assert_eq!(repaired.sources, vec![usb.id()]);
    assert!(repaired.bytes_written > 0);
    assert_eq!(health(&e, &e.this_mac, &v).await, TreeHealth::Intact);
    assert_eq!(read_back(&e, &e.this_mac, &v.tree, &v).await, files);
    // Nothing left: a second repair does nothing.
    let again = e.service.repair(&e.this_mac, &[usb], &ctx()).await.unwrap();
    assert_eq!((again.lost_chunks, again.repaired_chunks), (0, 0));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destination_that_encrypts_is_checked_without_the_password() {
    let e = env();
    let (usb, usb_root) = e.encrypted_pen_drive("CIFRADO").await;
    let plan = PlanId::new();
    let files = source(2 * 1024 * 1024);
    let v = write(&e, plan, &files, None).await;
    let copy = replicate(&e, &e.this_mac, &usb, &v).await.unwrap();
    // Locked (never unlocked in this session): only the SHA-256 of the sealed packs.
    let check = e
        .service
        .check_packs(&usb, PackSample::default(), &ctx())
        .await
        .unwrap()
        .unwrap();
    assert!(
        !check.deep && check.checked > 0 && check.damaged.is_empty(),
        "{check:?}"
    );
    let packs = pack_files(&usb_root);
    flip(&packs[0]);
    let check = e
        .service
        .check_packs(&usb, PackSample::default(), &ctx())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(check.damaged.len(), 1, "{check:?}");
    assert!(matches!(
        e.service
            .verify_tree(&usb, &copy.file, &copy.stored_sha256, &ctx())
            .await
            .unwrap()
            .unwrap(),
        TreeHealth::Damaged { .. }
    ));
    // Repaired from *Este Mac*, encrypted for the pen drive.
    let repaired = e
        .service
        .repair(&usb, std::slice::from_ref(&e.this_mac), &ctx())
        .await
        .unwrap();
    assert!(
        repaired.repaired_chunks > 0 && repaired.still_lost() == 0,
        "{repaired:?}"
    );
    e.unlock(&usb).await;
    let back = e
        .service
        .open_version(&usb, &copy.file, &v.sha256, &ctx())
        .await
        .unwrap();
    let mut read = BTreeMap::new();
    for (i, entry) in back.entries().iter().enumerate() {
        if entry.kind != ArchiveEntryKind::File {
            continue;
        }
        let mut reader = back.read(i).await.unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        read.insert(entry.path.strip_prefix("files/").unwrap().to_owned(), bytes);
    }
    assert_eq!(read, files);
}
