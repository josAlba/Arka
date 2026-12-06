//! Copies of deduplicated versions between destinations (ADR-013 §6) and "Exportar como
//! zip" (SDD §16.4) through [`DedupService`], on volumes of this computer: a copy sends
//! only the chunks the destination lacks (a pen drive that catches up after a change in
//! the middle of a big file receives one or two chunks), to and from a destination that
//! encrypts (reading from it needs it unlocked), a copy cut at the pack or at the tree
//! never leaves a tree without its chunks and the retry sends only what is missing, and a
//! version exported as a zip opens with any zip reader with the same SHA-256 per file.
//! With `--ignored`, a copy from a volume to MinIO cut half-way and resumed.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_time::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_application::ports::{
    ArchiveEntryKind, DestinationStore, IndexBackup, IndexFile, IndexFileKind, IndexFileStatus,
    IndexMeta, StoreError, TransferContext,
};
use arka_application::storage::crypto::{Credential, DestinationKeys, Encryptor, IDENTITY_FILE};
use arka_application::storage::dedup::{
    DedupOpenError, DedupRepositories, DedupWriteRequest, ReplicateError, ReplicateRequest,
    ReplicatedCopy, TargetLock,
};
use arka_application::storage::objects::{
    LockOwner, ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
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
use sha2::Digest;
use tokio_util::sync::CancellationToken;

const PASSWORD: &str = "una contraseña larga de pruebas";
/// A file name that must never be seen in clear in a destination that encrypts.
const SECRET_NAME: &str = "nominas-confidenciales.txt";

// --- Objects that fail once ------------------------------------------------------------------

/// Which write fails (once).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cut {
    /// The `n`-th pack uploaded (0-based).
    Pack(usize),
    /// The tree (after its packs and segment are in).
    Tree,
}

/// The objects of a destination with one write that fails.
struct Cutting {
    inner: Arc<dyn RepositoryObjects>,
    cut: Mutex<Option<Cut>>,
    packs: Mutex<usize>,
}

impl Cutting {
    fn new(inner: Arc<dyn RepositoryObjects>, cut: Cut) -> Self {
        Self {
            inner,
            cut: Mutex::new(Some(cut)),
            packs: Mutex::new(0),
        }
    }

    fn fails(&self, key: &ObjectKey) -> bool {
        let k = key.as_str();
        let mut cut = self.cut.lock().unwrap();
        let hit = match *cut {
            Some(Cut::Pack(n)) if k.contains("/packs/") => {
                let mut packs = self.packs.lock().unwrap();
                let hit = *packs == n;
                *packs += 1;
                hit
            }
            Some(Cut::Tree) => k.ends_with(".tree.zst") || k.ends_with(".tree.zst.age"),
            _ => false,
        };
        if hit {
            *cut = None;
        }
        hit
    }
}

#[async_trait]
impl RepositoryObjects for Cutting {
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        if self.fails(key) {
            return Err(StoreError::Io(format!("cut while writing {key}")));
        }
        self.inner.put(key, file, ctx).await
    }
    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        if self.fails(key) {
            return Err(StoreError::Io(format!("cut while writing {key}")));
        }
        self.inner.put_bytes(key, bytes).await
    }
    async fn get(
        &self,
        key: &ObjectKey,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.inner.get(key, ctx).await
    }
    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.inner.get_range(key, offset, len, ctx).await
    }
    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError> {
        self.inner.stat(key).await
    }
    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError> {
        self.inner.list(prefix).await
    }
    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError> {
        self.inner.delete(key).await
    }
    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        self.inner.remove_orphans().await
    }
    fn local_path(&self, key: &ObjectKey) -> Option<PathBuf> {
        self.inner.local_path(key)
    }
}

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

    fn cut(&self, d: &Destination, inner: Arc<dyn RepositoryObjects>, cut: Cut) {
        self.stores
            .objects
            .lock()
            .unwrap()
            .insert(d.id(), Arc::new(Cutting::new(inner, cut)));
    }

    fn uncut(&self, d: &Destination) {
        self.stores.objects.lock().unwrap().remove(&d.id());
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

fn sha(bytes: &[u8]) -> String {
    arka_dedup::hex::encode(&sha2::Sha256::digest(bytes))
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

/// Bytes of the packs of a repository on a volume.
fn pack_bytes(root: &Path) -> u64 {
    files_under(&root.join(".arka/dedup/packs"))
        .iter()
        .map(|p| std::fs::metadata(p).unwrap().len())
        .sum()
}

fn trees(root: &Path) -> Vec<String> {
    files_under(root)
        .iter()
        .map(|p| p.to_string_lossy().into_owned())
        .filter(|p| p.ends_with(".tree.zst") || p.ends_with(".tree.zst.age"))
        .collect()
}

// --- Tests ------------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pen_drive_that_catches_up_receives_only_the_chunks_it_lacks() {
    let e = env();
    let (usb, usb_root) = e.pen_drive("PENDRIVE");
    let plan = PlanId::new();
    let v1_files = source(12 * 1024 * 1024);
    let v1 = write(&e, plan, &v1_files, None).await;

    // 1. The first copy sends every chunk and reads back the same bytes.
    let first = replicate(&e, &e.this_mac, &usb, &v1).await.unwrap();
    assert!(first.chunks_sent > 5, "{first:?}");
    assert_eq!(first.chunks_present, 0);
    assert!(!first.already_there);
    assert_eq!(first.key, None);
    assert_eq!(first.file, v1.tree, "in clear, the same name");
    assert_eq!(pack_bytes(&usb_root), first.pack_bytes_sent);
    assert_eq!(read_back(&e, &usb, &first.file, &v1).await, v1_files);

    // 2. A change in the middle of the big file while the pen drive was away.
    let mut v2_files = v1_files.clone();
    let big = v2_files.get_mut("big.bin").unwrap();
    let middle = big.len() / 2;
    big[middle..middle + 4].copy_from_slice(b"ARKA");
    v2_files.insert("nuevo.txt".into(), b"recien llegado".to_vec());
    let v2 = write(&e, plan, &v2_files, Some(&v1)).await;
    let before = pack_bytes(&usb_root);
    let second = replicate(&e, &e.this_mac, &usb, &v2).await.unwrap();
    assert!(
        (1..=4).contains(&second.chunks_sent),
        "one or two chunks of the big file and the new one: {second:?}"
    );
    assert!(second.chunks_present >= first.chunks_sent - 2, "{second:?}");
    assert!(
        second.pack_bytes_sent < 10 * 1024 * 1024,
        "much less than the big file: {second:?}"
    );
    assert_eq!(pack_bytes(&usb_root) - before, second.pack_bytes_sent);
    assert_eq!(read_back(&e, &usb, &second.file, &v2).await, v2_files);
    // The first version is still readable there.
    assert_eq!(read_back(&e, &usb, &first.file, &v1).await, v1_files);

    // 3. Repeating it (a resumed delivery): nothing is sent.
    let again = replicate(&e, &e.this_mac, &usb, &v2).await.unwrap();
    assert!(again.already_there);
    assert_eq!(again.chunks_sent, 0);
    assert_eq!(again.stored_sha256, second.stored_sha256);
    assert_eq!(trees(&usb_root).len(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copies_to_a_destination_that_encrypts_and_from_it_once_unlocked() {
    let e = env();
    let (sealed, sealed_root) = e.encrypted_pen_drive("CIFRADO").await;
    let (clear, _) = e.pen_drive("CLARO");
    let plan = PlanId::new();
    let files = source(3 * 1024 * 1024);
    let v = write(&e, plan, &files, None).await;

    // Encrypted for the public key of the destination: no password needed.
    let copy = replicate(&e, &e.this_mac, &sealed, &v).await.unwrap();
    assert!(copy.file.as_str().ends_with(".tree.zst.age"), "{copy:?}");
    assert_eq!(
        copy.key.as_ref(),
        sealed.encryption().map(|k| &k.key),
        "sealed with the key of the destination"
    );
    for path in files_under(&sealed_root) {
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !bytes
                .windows(SECRET_NAME.len())
                .any(|w| w == SECRET_NAME.as_bytes()),
            "a file name in clear in {}",
            path.display()
        );
    }

    // Reading from it needs it unlocked.
    let locked = replicate(&e, &sealed, &clear, &v).await.unwrap_err();
    assert!(
        matches!(locked, ReplicateError::Source(StoreError::Locked(_))),
        "{locked:?}"
    );
    assert!(locked.is_transient(), "the copy keeps waiting");
    e.unlock(&sealed).await;
    assert_eq!(read_back(&e, &sealed, &copy.file, &v).await, files);
    let decrypted = replicate(&e, &sealed, &clear, &v).await.unwrap();
    assert_eq!(decrypted.key, None);
    assert_eq!(decrypted.file, v.tree);
    assert_eq!(
        decrypted.stored_sha256, v.sha256,
        "in clear the tree is the one of the version"
    );
    assert_eq!(read_back(&e, &clear, &decrypted.file, &v).await, files);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cut_copy_never_leaves_a_tree_without_its_chunks_and_resumes() {
    let e = env();
    let (usb, usb_root) = e.pen_drive("PENDRIVE");
    let plan = PlanId::new();
    // Two packs at least (32 MiB each).
    let files = source(40 * 1024 * 1024);
    let v = write(&e, plan, &files, None).await;
    let inner = e.stores.registry.objects(&usb).await.unwrap();

    // Cut at the second pack: nothing of the copy stays (no segment names its packs).
    e.cut(&usb, inner.clone(), Cut::Pack(1));
    let cut = replicate(&e, &e.this_mac, &usb, &v).await.unwrap_err();
    assert!(cut.is_transient(), "{cut:?}");
    assert!(trees(&usb_root).is_empty());
    assert_eq!(pack_bytes(&usb_root), 0, "the uploaded pack was deleted");

    // Cut at the tree: the packs and their segment are in, the tree is not.
    e.cut(&usb, inner.clone(), Cut::Tree);
    let cut = replicate(&e, &e.this_mac, &usb, &v).await.unwrap_err();
    assert!(
        matches!(cut, ReplicateError::Target(DedupOpenError::Store(_))),
        "{cut:?}"
    );
    assert!(
        trees(&usb_root).is_empty(),
        "never a tree before its commit"
    );
    let sent = pack_bytes(&usb_root);
    assert!(sent > 32 * 1024 * 1024);

    // The retry sends no chunk: only the tree.
    e.uncut(&usb);
    let resumed = replicate(&e, &e.this_mac, &usb, &v).await.unwrap();
    assert_eq!(resumed.chunks_sent, 0, "{resumed:?}");
    assert_eq!(pack_bytes(&usb_root), sent);
    assert_eq!(trees(&usb_root).len(), 1);
    assert_eq!(read_back(&e, &usb, &resumed.file, &v).await, files);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_version_exported_as_zip_opens_without_arka() {
    let e = env();
    let plan = PlanId::new();
    let files = source(3 * 1024 * 1024);
    let v = write(&e, plan, &files, None).await;
    let folder = e.dir.path().join("Descargas");
    std::fs::create_dir_all(&folder).unwrap();
    let zip = e
        .service
        .export_zip(&e.this_mac, &v.tree, &v.sha256, &folder, "web.zip", &ctx())
        .await
        .unwrap();
    assert_eq!(zip.path, folder.join("web.zip"));
    assert_eq!(zip.files, files.len() as u64);
    assert_eq!(sha(&std::fs::read(&zip.path).unwrap()), zip.sha256.as_str());
    let sidecar = std::fs::read_to_string(folder.join("web.zip.sha256")).unwrap();
    assert!(sidecar.starts_with(zip.sha256.as_str()));
    // No temporary left.
    let names: HashSet<String> = std::fs::read_dir(&folder)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        names,
        HashSet::from(["web.zip".to_owned(), "web.zip.sha256".to_owned()])
    );

    // Any zip reader: the same SHA-256 per file, the manifest and the index of a zip version.
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&zip.path).unwrap()).unwrap();
    let mut read = BTreeMap::new();
    let mut manifest = String::new();
    let mut index = Vec::new();
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).unwrap();
        let name = entry.name().unwrap().into_owned();
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).unwrap();
        if let Some(path) = name.strip_prefix("files/") {
            read.insert(path.to_owned(), sha(&bytes));
        } else if name == "manifest.json" {
            manifest = String::from_utf8(bytes).unwrap();
        } else if name == ".arka/index.sqlite" {
            index = bytes;
        }
    }
    let expected: BTreeMap<String, String> =
        files.iter().map(|(p, b)| (p.clone(), sha(b))).collect();
    assert_eq!(read, expected);
    let json: serde_json::Value = serde_json::from_str(&manifest).unwrap();
    assert_eq!(json["format"], "arka-backup");
    assert_eq!(json["entries"].as_array().unwrap().len(), files.len());
    let db = e.dir.path().join("index.sqlite");
    std::fs::write(&db, index).unwrap();
    let conn = rusqlite::Connection::open(&db).unwrap();
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, 2, "the index of a zip version");
    let entry: String = conn
        .query_row(
            "SELECT zip_entry FROM files WHERE path = 'big.bin'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(entry, "files/big.bin");

    // `unzip -t`, when the system has it.
    if let Ok(out) = std::process::Command::new("unzip")
        .arg("-t")
        .arg(&zip.path)
        .output()
    {
        assert!(
            out.status.success(),
            "unzip -t: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }

    // A second export never overwrites the first.
    let second = e
        .service
        .export_zip(&e.this_mac, &v.tree, &v.sha256, &folder, "web.zip", &ctx())
        .await
        .unwrap();
    assert_eq!(second.path, folder.join("web (2).zip"));
}

// --- Docker: MinIO ----------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (cgr.dev/chainguard/minio)"]
async fn a_copy_from_a_volume_to_minio_resumes_after_a_cut() {
    use arka_domain::inventory::SecretRef;
    use arka_domain::storage::{AccessKeyId, BucketName, HttpsUrl, S3Provider, S3Region};
    use arka_engines::cloud::http::{HttpClient, Origin};
    use arka_engines::cloud::s3::{S3Client, S3Config};
    use arka_infrastructure::destinations::{CloudDestinationStore, CloudObjects};
    use testcontainers::core::IntoContainerPort;
    use testcontainers::runners::AsyncRunner;
    use testcontainers::{GenericImage, ImageExt};

    let user = "arka-test";
    let password = format!("Arka-{}", uuid::Uuid::now_v7().simple());
    let container = GenericImage::new("cgr.dev/chainguard/minio", "latest")
        .with_exposed_port(9000.tcp())
        .with_env_var("MINIO_ROOT_USER", user)
        .with_env_var("MINIO_ROOT_PASSWORD", password.as_str())
        .with_cmd(["server", "/tmp/minio-data"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start minio");
    let port = container.get_host_port_ipv4(9000).await.unwrap();
    let client = S3Client::new(
        HttpClient::new(),
        S3Config {
            endpoint: Origin {
                tls: false,
                host: "127.0.0.1".into(),
                port,
            },
            base_path: String::new(),
            bucket: "arka-dedup".into(),
            path_style: true,
            credentials: arka_engines::cloud::sigv4::Credentials {
                access_key: user.into(),
                secret_key: SecretString::from(password.clone()),
                region: "us-east-1".into(),
            },
        },
    );
    let cancel = CancellationToken::new();
    let mut ready = false;
    for _ in 0..120 {
        if client.create_bucket(&cancel).await.is_ok() {
            ready = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    assert!(ready, "minio never became ready");
    let location = DestinationLocation::S3 {
        provider: S3Provider::Minio,
        endpoint: Some(HttpsUrl::new(format!("http://127.0.0.1:{port}")).unwrap()),
        region: S3Region::new("us-east-1").unwrap(),
        bucket: BucketName::new("arka-dedup").unwrap(),
        prefix: RelativePath::new("copias/arka").unwrap(),
        path_style: true,
        access_key: AccessKeyId::new(user).unwrap(),
        secret: SecretRef::new("arka/dest/s3/secret").unwrap(),
    };
    let secrets = Arc::new(MemorySecretStore::default());
    secrets.insert("arka/dest/s3/secret", &password);
    let mut minio = Destination::add(
        DestinationId::new(),
        DestinationName::new("MinIO").unwrap(),
        DestinationKind::S3Compatible,
        location.clone(),
        Timestamp::now(),
    )
    .unwrap();
    minio.pull_events();
    let store = Arc::new(
        CloudDestinationStore::new(minio.id(), &location, secrets, HttpClient::new()).unwrap(),
    );
    let remote: Arc<dyn RepositoryObjects> = Arc::new(CloudObjects::new(store));

    let e = env();
    let (usb, _) = e.pen_drive("PENDRIVE");
    let plan = PlanId::new();
    let files = source(40 * 1024 * 1024);
    let v = write(&e, plan, &files, None).await;
    // The source of the transfer is the pen drive.
    let on_usb = replicate(&e, &e.this_mac, &usb, &v).await.unwrap();

    // Cut at the second pack, then at the tree: never a tree without its chunks.
    e.cut(&minio, remote.clone(), Cut::Pack(1));
    let cut = replicate(&e, &usb, &minio, &v).await.unwrap_err();
    assert!(cut.is_transient(), "{cut:?}");
    let listed = |prefix: &'static str| {
        let remote = remote.clone();
        async move {
            remote
                .list(&ObjectPrefix::new(prefix).unwrap())
                .await
                .unwrap()
                .into_iter()
                .map(|o| o.key.as_str().to_owned())
                .collect::<Vec<_>>()
        }
    };
    assert!(
        listed("web-01").await.is_empty(),
        "no tree after the cut at a pack"
    );
    e.cut(&minio, remote.clone(), Cut::Tree);
    replicate(&e, &usb, &minio, &v).await.unwrap_err();
    assert!(
        !listed("web-01")
            .await
            .iter()
            .any(|k| k.ends_with(".tree.zst")),
        "no tree after the cut at the tree"
    );
    e.uncut(&minio);
    e.stores
        .objects
        .lock()
        .unwrap()
        .insert(minio.id(), remote.clone());
    let resumed = replicate(&e, &usb, &minio, &v).await.unwrap();
    assert_eq!(resumed.chunks_sent, 0, "{resumed:?}");
    assert_eq!(read_back(&e, &minio, &resumed.file, &v).await, files);
    assert_eq!(on_usb.stored_sha256, resumed.stored_sha256);
    drop(container);
}
