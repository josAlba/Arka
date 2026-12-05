//! The contract of `RepositoryObjects` (ADR-013 §3, SDD §12.4): every destination family
//! passes the same battery (nothing visible before commit, coherent listings, exact ranges,
//! delete, orphans after a cut, the repository lock). The volume runs in every
//! `cargo test`; SFTP, FTP, MinIO and WebDAV need Docker (`--ignored`).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod phase2;
mod tofu;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arka_application::files::ports::{Precondition, RemoteFs};
use arka_application::ports::{EntryMeta, ResolvedAccess, StoreError, TransferContext};
use arka_application::storage::objects::{
    LockOutcome, LockOwner, ObjectKey, ObjectPrefix, RepositoryLockKind, RepositoryLocks,
    RepositoryObjects,
};
use arka_application::storage::ports::DestinationStores;
use arka_application::testing::MemorySecretStore;
use arka_domain::inventory::{Access, FtpSecurity, Host, Port, SecretRef, SshAuth, Username};
use arka_domain::shared::{DestinationId, ServerId};
use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationName, FileSystemKind,
    RelativePath, THIS_MAC_DESTINATION, VolumeUuid,
};
use arka_domain::tasks::RemotePath;
use arka_infrastructure::connectors::{FtpConnector, SftpConnector};
use arka_infrastructure::destinations::{
    CloudDestinationStore, CloudObjects, DestinationRegistry, ObjectLocks, RemoteDestinationStore,
    RemoteObjects, StaticVolumeWatcher, VolumeObjects,
};
use arka_infrastructure::repository::{LocalStorage, StoreConfig, VolumeDestination};
use chrono::{DateTime, TimeDelta, Utc};
use futures::io::AsyncReadExt;
use secrecy::SecretString;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

// --- The battery -----------------------------------------------------------------------------

/// Direct access to the destination, hidden files included (to see temporaries and plant
/// the leftovers of a crash).
#[async_trait::async_trait]
trait Raw: Send + Sync {
    /// Every file under `dir` (relative to the root), recursively.
    async fn files(&self, dir: &str) -> Vec<String>;
    /// Writes a file as is (no atomic write).
    async fn plant(&self, relative: &str, bytes: &[u8]);
}

fn key(text: &str) -> ObjectKey {
    ObjectKey::new(text).unwrap()
}

fn prefix(text: &str) -> ObjectPrefix {
    ObjectPrefix::new(text).unwrap()
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u64 * 31 + u64::from(seed)) as u8)
        .collect()
}

fn staged(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

async fn read_all(objects: &dyn RepositoryObjects, key: &ObjectKey) -> Vec<u8> {
    let mut out = Vec::new();
    objects
        .get(key, &ctx())
        .await
        .unwrap()
        .read_to_end(&mut out)
        .await
        .unwrap();
    out
}

/// A range, or why it could not be read (at the call or while streaming).
async fn range(
    objects: &dyn RepositoryObjects,
    key: &ObjectKey,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, String> {
    let mut reader = objects
        .get_range(key, offset, len, &ctx())
        .await
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    reader
        .read_to_end(&mut out)
        .await
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn keys(list: &[arka_application::storage::objects::StoredObject]) -> Vec<&str> {
    list.iter().map(|o| o.key.as_str()).collect()
}

const PACK: &str =
    ".arka/dedup/packs/ab/ab0f1e2d3c4b5a69788796a5b4c3d2e1f00112233445566778899aabbccddeef.pack";
const SEGMENT: &str = ".arka/dedup/index/2026-11-29T031500Z-01937a2e5c1f7c3e9a102b6f0d8e4c11.idx";
const REPO: &str = ".arka/dedup/repo.json";
const TREE: &str = "web-01/files-www/2026-11-29_031500.tree.zst";
const CUT: &str =
    ".arka/dedup/packs/cd/cd00000000000000000000000000000000000000000000000000000000000000.pack";

/// Everything but the lock and the cut.
async fn objects_contract(objects: &dyn RepositoryObjects, raw: &dyn Raw) {
    let staging = tempfile::tempdir().unwrap();
    assert!(
        objects
            .list(&ObjectPrefix::dedup())
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        objects.remove_orphans().await.unwrap(),
        0,
        "nothing to clean"
    );
    assert_eq!(objects.stat(&key(PACK)).await.unwrap(), None);
    assert!(matches!(
        objects.get(&key(PACK), &ctx()).await,
        Err(StoreError::NotFound(_))
    ));

    // A pack from the staging area.
    let pack_bytes = pattern(300 * 1024 + 17, 1);
    let file = staged(staging.path(), "p.pack", &pack_bytes);
    let stored = objects.put(&key(PACK), &file, &ctx()).await.unwrap();
    assert_eq!(stored.key, key(PACK));
    assert_eq!(stored.size.bytes(), pack_bytes.len() as u64);
    let stat = objects.stat(&key(PACK)).await.unwrap().unwrap();
    assert_eq!(stat.size.bytes(), pack_bytes.len() as u64);
    assert!(file.exists(), "the staged file stays");
    assert_eq!(read_all(objects, &key(PACK)).await, pack_bytes);

    // Exact ranges.
    let end = pack_bytes.len() as u64;
    assert_eq!(
        range(objects, &key(PACK), 0, 10).await.unwrap(),
        &pack_bytes[..10]
    );
    assert_eq!(
        range(objects, &key(PACK), 1000, 70_000).await.unwrap(),
        &pack_bytes[1000..71_000]
    );
    assert_eq!(
        range(objects, &key(PACK), end - 7, 7).await.unwrap(),
        &pack_bytes[pack_bytes.len() - 7..]
    );
    assert_eq!(
        range(objects, &key(PACK), 5, 0).await.unwrap(),
        Vec::<u8>::new()
    );
    assert!(
        range(objects, &key(PACK), end - 5, 10).await.is_err(),
        "past the end"
    );
    assert!(
        range(objects, &key(PACK), end + 1, 1).await.is_err(),
        "past the end"
    );
    assert!(range(objects, &key(CUT), 0, 1).await.is_err(), "missing");

    // Small objects, and a tree outside `.arka/dedup/`.
    objects
        .put_bytes(&key(SEGMENT), b"segment".to_vec())
        .await
        .unwrap();
    objects
        .put_bytes(&key(REPO), b"{\"format\":1}".to_vec())
        .await
        .unwrap();
    let tree = staged(staging.path(), "t.tree.zst", b"tree");
    objects.put(&key(TREE), &tree, &ctx()).await.unwrap();

    // Coherent listings: recursive, sorted, by folder, no temporaries.
    let all = objects.list(&ObjectPrefix::dedup()).await.unwrap();
    assert_eq!(keys(&all), [SEGMENT, PACK, REPO], "sorted by key");
    assert_eq!(all[1].size.bytes(), pack_bytes.len() as u64);
    assert_eq!(
        keys(&objects.list(&prefix(".arka/dedup/packs")).await.unwrap()),
        [PACK]
    );
    assert_eq!(
        keys(
            &objects
                .list(&prefix(".arka/dedup/packs/ab/"))
                .await
                .unwrap()
        ),
        [PACK]
    );
    assert_eq!(
        keys(&objects.list(&prefix(".arka/dedup/index")).await.unwrap()),
        [SEGMENT]
    );
    assert!(
        objects
            .list(&prefix(".arka/dedup/locks"))
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        keys(&objects.list(&prefix("web-01")).await.unwrap()),
        [TREE]
    );

    // Replacing is atomic and complete.
    objects
        .put_bytes(&key(REPO), b"{\"format\":2}".to_vec())
        .await
        .unwrap();
    assert_eq!(read_all(objects, &key(REPO)).await, b"{\"format\":2}");
    let bigger = staged(staging.path(), "s.idx", &pattern(70_000, 3));
    objects.put(&key(SEGMENT), &bigger, &ctx()).await.unwrap();
    assert_eq!(read_all(objects, &key(SEGMENT)).await, pattern(70_000, 3));

    // Delete (absent is fine).
    objects.delete(&key(PACK)).await.unwrap();
    objects.delete(&key(PACK)).await.unwrap();
    assert_eq!(objects.stat(&key(PACK)).await.unwrap(), None);
    assert!(objects.get(&key(PACK), &ctx()).await.is_err());
    assert!(!raw.files(".arka/dedup").await.iter().any(|f| f == PACK));
    assert!(
        raw.files(".arka/dedup").await.iter().all(|f| !f
            .rsplit('/')
            .next()
            .unwrap()
            .starts_with('.')),
        "no temporary left by the writes"
    );
    objects.delete(&key(SEGMENT)).await.unwrap();
    objects.delete(&key(REPO)).await.unwrap();
    objects.delete(&key(TREE)).await.unwrap();
}

/// A write cut in the middle (cancelled) leaves nothing visible; the leftovers of a crash
/// are invisible and `remove_orphans` deletes them (and only under `.arka/dedup/`).
async fn cut_contract(objects: &dyn RepositoryObjects, raw: &dyn Raw) {
    let staging = tempfile::tempdir().unwrap();
    let bytes = pattern(12 * 1024 * 1024 + 5, 9);
    let file = staged(staging.path(), "cut.pack", &bytes);
    let cancel = CancellationToken::new();
    let started = Arc::new(AtomicBool::new(false));
    let cut = {
        let (cancel, started) = (cancel.clone(), started.clone());
        TransferContext::new(cancel.clone(), move |t| {
            if t.bytes > 0 {
                started.store(true, Ordering::SeqCst);
                cancel.cancel();
            }
        })
    };
    let result = objects.put(&key(CUT), &file, &cut).await;
    assert!(result.is_err(), "a cancelled write fails");
    assert!(started.load(Ordering::SeqCst), "it was cut mid-object");
    assert_eq!(
        objects.stat(&key(CUT)).await.unwrap(),
        None,
        "nothing visible"
    );
    assert!(
        objects
            .list(&ObjectPrefix::dedup())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(!raw.files(".arka/dedup").await.iter().any(|f| f == CUT));

    // What a crash leaves: hidden temporaries, never listed, removed as orphans.
    let leftovers = [
        ".arka/dedup/packs/cd/.cd00.pack.arka-4242-0-1.partial",
        ".arka/dedup/index/.seg.idx.arka-0190abcdef.partial",
    ];
    for left in leftovers {
        raw.plant(left, b"half a pack").await;
    }
    raw.plant("web-01/files-www/.t.tree.zst.arka-1-0-0.partial", b"x")
        .await;
    assert!(
        objects
            .list(&ObjectPrefix::dedup())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(objects.remove_orphans().await.unwrap() >= 2);
    let after = raw.files(".arka/dedup").await;
    assert!(
        after.iter().all(|f| !f.ends_with(".partial")),
        "no temporary left: {after:?}"
    );
    assert!(
        raw.files("web-01")
            .await
            .iter()
            .any(|f| f.ends_with(".partial")),
        "outside .arka/dedup it is the store's job"
    );

    // A complete write afterwards works.
    objects.put(&key(CUT), &file, &ctx()).await.unwrap();
    assert_eq!(
        objects.stat(&key(CUT)).await.unwrap().unwrap().size.bytes(),
        bytes.len() as u64
    );
    assert_eq!(
        range(objects, &key(CUT), 9 * 1024 * 1024, 64)
            .await
            .unwrap(),
        &bytes[9 * 1024 * 1024..9 * 1024 * 1024 + 64]
    );
    objects.delete(&key(CUT)).await.unwrap();
}

fn at(minutes: i64) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339("2026-11-29T10:00:00Z")
        .unwrap()
        .with_timezone(&Utc)
        + TimeDelta::minutes(minutes)
}

fn owner(id: &str, host: &str) -> LockOwner {
    LockOwner {
        install_id: id.into(),
        host: host.into(),
    }
}

/// Acquire, refresh and expiry of the repository lock.
async fn lock_contract(objects: &dyn RepositoryObjects, raw: &dyn Raw) {
    let locks = ObjectLocks;
    let a = owner("0193aaaa-0000-7000-8000-00000000000a", "mac-mini");
    let b = owner("0193bbbb-0000-7000-8000-00000000000b", "macbook");
    let w = RepositoryLockKind::Write;
    assert_eq!(
        locks.acquire(objects, &a, w, at(0)).await.unwrap(),
        LockOutcome::Acquired
    );
    // Taking it again (same installation) is fine.
    assert_eq!(
        locks.acquire(objects, &a, w, at(1)).await.unwrap(),
        LockOutcome::Acquired
    );
    match locks.acquire(objects, &b, w, at(2)).await.unwrap() {
        LockOutcome::Held(holder) => {
            assert_eq!(holder.install_id, a.install_id);
            assert_eq!(holder.host, "mac-mini");
            assert_eq!(holder.kind, RepositoryLockKind::Write);
            assert_eq!(holder.refreshed_at, Some(at(1)));
        }
        other => panic!("{other:?}"),
    }
    // Renewed at 20: live until 50.
    assert_eq!(
        locks.refresh(objects, &a, w, at(20)).await.unwrap(),
        LockOutcome::Acquired
    );
    assert!(matches!(
        locks.acquire(objects, &b, w, at(49)).await.unwrap(),
        LockOutcome::Held(_)
    ));
    // Stale: B takes it and removes A's lock.
    assert_eq!(
        locks.acquire(objects, &b, w, at(50)).await.unwrap(),
        LockOutcome::Acquired
    );
    let files = raw.files(".arka/dedup/locks").await;
    assert_eq!(
        files,
        [format!(".arka/dedup/locks/{}.json", b.install_id)],
        "{files:?}"
    );
    // A comes back: it lost the lock.
    match locks.refresh(objects, &a, w, at(51)).await.unwrap() {
        LockOutcome::Held(holder) => assert_eq!(holder.install_id, b.install_id),
        other => panic!("{other:?}"),
    }
    locks.release(objects, &b).await.unwrap();
    locks.release(objects, &b).await.unwrap();
    assert!(
        objects
            .list(&prefix(".arka/dedup/locks"))
            .await
            .unwrap()
            .is_empty()
    );

    // A prune lock is reported as such; an unreadable lock is stale.
    assert_eq!(
        locks
            .acquire(objects, &a, RepositoryLockKind::Prune, at(60))
            .await
            .unwrap(),
        LockOutcome::Acquired
    );
    match locks.acquire(objects, &b, w, at(61)).await.unwrap() {
        LockOutcome::Held(holder) => assert_eq!(holder.kind, RepositoryLockKind::Prune),
        other => panic!("{other:?}"),
    }
    locks.release(objects, &a).await.unwrap();
    raw.plant(".arka/dedup/locks/broken.json", b"{ not json")
        .await;
    assert_eq!(
        locks.acquire(objects, &b, w, at(62)).await.unwrap(),
        LockOutcome::Acquired
    );
    assert_eq!(
        keys(&objects.list(&prefix(".arka/dedup/locks")).await.unwrap()),
        [format!(".arka/dedup/locks/{}.json", b.install_id).as_str()]
    );
    locks.release(objects, &b).await.unwrap();
    assert!(
        locks
            .acquire(objects, &owner("../x", "h"), w, at(63))
            .await
            .is_err(),
        "an installation id is a plain name"
    );
}

async fn full_contract(objects: &dyn RepositoryObjects, raw: &dyn Raw) {
    objects_contract(objects, raw).await;
    cut_contract(objects, raw).await;
    lock_contract(objects, raw).await;
}

// --- Volumes ---------------------------------------------------------------------------------

struct Folder(PathBuf);

fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read {
        let path = entry.unwrap().path();
        if path.is_dir() {
            walk(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).unwrap();
            let parts: Vec<String> = rel
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            out.push(parts.join("/"));
        }
    }
}

#[async_trait::async_trait]
impl Raw for Folder {
    async fn files(&self, dir: &str) -> Vec<String> {
        let mut out = Vec::new();
        walk(&self.0, &self.0.join(dir), &mut out);
        out.sort();
        out
    }

    async fn plant(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_volume_follows_the_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("Arka");
    let config = StoreConfig::new(&root).with_volumes_dir(dir.path().join("Volumes"));
    let objects = VolumeObjects::new(move || Ok(config.clone()));
    full_contract(&objects, &Folder(root.clone())).await;
    // Reads in place.
    objects.put_bytes(&key(REPO), b"{}".to_vec()).await.unwrap();
    let local = objects.local_path(&key(REPO)).unwrap();
    assert_eq!(local, root.join(".arka").join("dedup").join("repo.json"));
    assert_eq!(std::fs::read(local).unwrap(), b"{}");
    assert!(
        root.join(".arka-repository.json").exists(),
        "a repository root"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(root.join(".arka/dedup/packs"))
            .map(|m| m.permissions().mode() & 0o777)
            .ok();
        assert!(mode.is_none() || mode == Some(0o700), "{mode:?}");
        let mode = std::fs::metadata(root.join(".arka/dedup"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_registry_resolves_the_objects_of_every_destination() {
    let dir = tempfile::tempdir().unwrap();
    let mount = tempfile::tempdir().unwrap();
    let mac_root = dir.path().join("ArkaBackups");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&mac_root).with_staging(dir.path().join("staging")),
    ));
    let watcher = Arc::new(StaticVolumeWatcher::new());
    let mut volume = StaticVolumeWatcher::volume(
        "1234-ABCD",
        "KINGSTON",
        mount.path(),
        arka_application::storage::ports::VolumeKind::Removable,
    )
    .unwrap();
    volume.file_system = FileSystemKind::ExFat;
    watcher.mount(volume);
    let registry = DestinationRegistry::new(
        Arc::new(VolumeDestination::new(storage)),
        watcher.clone(),
        Arc::new(MemorySecretStore::default()),
    );
    let usb = Destination::add(
        DestinationId::new(),
        DestinationName::new("Pendrive azul").unwrap(),
        DestinationKind::UsbStick,
        DestinationLocation::Volume {
            volume: VolumeUuid::new("1234-ABCD").unwrap(),
            root: RelativePath::new("Arka").unwrap(),
            share: None,
        },
        Utc::now(),
    )
    .unwrap();
    let a = registry.objects(&usb).await.unwrap();
    let b = registry.objects(&usb).await.unwrap();
    assert!(Arc::ptr_eq(&a, &b), "cached with the store");
    a.put_bytes(&key(REPO), b"usb".to_vec()).await.unwrap();
    assert_eq!(
        std::fs::read(mount.path().join("Arka/.arka/dedup/repo.json")).unwrap(),
        b"usb"
    );
    assert_eq!(registry.in_flight(usb.id()), 0);

    // Este Mac: the folder of the settings.
    let this_mac = Destination::this_mac(DestinationName::new("Este Mac").unwrap(), Utc::now());
    assert_eq!(this_mac.id(), THIS_MAC_DESTINATION);
    let mac = registry.objects(&this_mac).await.unwrap();
    mac.put_bytes(&key(REPO), b"mac".to_vec()).await.unwrap();
    assert_eq!(
        std::fs::read(mac_root.join(".arka/dedup/repo.json")).unwrap(),
        b"mac"
    );

    // Unplugged: unavailable, nothing written anywhere.
    watcher.unmount(&VolumeUuid::new("1234-ABCD").unwrap());
    assert!(matches!(
        a.put_bytes(&key(SEGMENT), b"x".to_vec()).await,
        Err(StoreError::Unavailable(_))
    ));
    assert!(matches!(
        a.stat(&key(REPO)).await,
        Err(StoreError::Unavailable(_))
    ));
    assert_eq!(a.local_path(&key(REPO)), None);
}

// --- Docker: SFTP and FTP --------------------------------------------------------------------

fn resolved(id: DestinationId, access: Access, secrets: &[(&str, &str)]) -> ResolvedAccess {
    ResolvedAccess::new(
        ServerId::from_uuid(*id.as_uuid()),
        Host::parse("127.0.0.1").unwrap(),
        access,
        Duration::from_secs(30),
        secrets
            .iter()
            .map(|(r, s)| (SecretRef::new(*r).unwrap(), SecretString::from(*s)))
            .collect(),
    )
}

fn secrets(pairs: &[(&str, &str)]) -> Arc<MemorySecretStore> {
    let store = Arc::new(MemorySecretStore::default());
    for (r, s) in pairs {
        store.insert(r, s);
    }
    store
}

/// A folder of a server, through its `RemoteFs`.
struct Remote {
    fs: Arc<dyn RemoteFs>,
    conn: ResolvedAccess,
    root: String,
}

#[async_trait::async_trait]
impl Raw for Remote {
    async fn files(&self, dir: &str) -> Vec<String> {
        let mut out = Vec::new();
        let mut pending = vec![dir.to_owned()];
        while let Some(dir) = pending.pop() {
            let path = RemotePath::new(format!("{}/{dir}", self.root)).unwrap();
            let Ok(entries) = self.fs.list(&self.conn, &path).await else {
                continue;
            };
            for e in entries {
                let name = e.relative.rsplit('/').next().unwrap().to_owned();
                let child = format!("{dir}/{name}");
                match e.kind {
                    arka_application::dto::EntryKind::Directory => pending.push(child),
                    _ => out.push(child),
                }
            }
        }
        out.sort();
        out
    }

    async fn plant(&self, relative: &str, bytes: &[u8]) {
        let mut current = String::new();
        let dir = relative.rsplit_once('/').map_or("", |(d, _)| d);
        for part in format!("{}/{dir}", self.root)
            .split('/')
            .filter(|p| !p.is_empty())
        {
            current.push('/');
            current.push_str(part);
            let _ = self
                .fs
                .create_dir(&self.conn, &RemotePath::new(&current).unwrap())
                .await;
        }
        // A plain write of a hidden name: `write_atomic` of a name that is itself hidden.
        self.fs
            .write_atomic(
                &self.conn,
                &RemotePath::new(format!("{}/{relative}", self.root)).unwrap(),
                &EntryMeta::default(),
                Box::new(futures::io::Cursor::new(bytes.to_vec())),
                Precondition::Any,
                &ctx(),
            )
            .await
            .unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn sftp_follows_the_contract() {
    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd(["foo:pass-Arka1:1001:100:upload"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(22).await.unwrap();
    let id = DestinationId::new();
    let pairs = [("arka/dest/sftp", "pass-Arka1")];
    let access = |host_key| Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new("foo").unwrap(),
        auth: SshAuth::Password(SecretRef::new("arka/dest/sftp").unwrap()),
        host_key,
        jump: None,
    };
    let sftp = Arc::new(SftpConnector::new());
    let host_key = Some(
        tofu::trust_on_first_use(sftp.as_ref(), |key| resolved(id, access(key), &pairs))
            .await
            .0,
    );
    let store = Arc::new(RemoteDestinationStore::new(
        id,
        Host::parse("127.0.0.1").unwrap(),
        access(host_key.clone()),
        RemotePath::new("/upload/arka").unwrap(),
        sftp.clone(),
        None,
        secrets(&pairs),
    ));
    let objects = RemoteObjects::new(store);
    let raw = Remote {
        fs: sftp,
        conn: resolved(id, access(host_key), &pairs),
        root: "/upload/arka".into(),
    };
    full_contract(&objects, &raw).await;
    assert_eq!(objects.local_path(&key(REPO)), None);
    drop(container);
}

async fn start_ftp(pasv: u16) -> ContainerAsync<GenericImage> {
    let mut image = GenericImage::new("delfer/alpine-ftp-server", "latest")
        .with_mapped_port(pasv + 10, 21.tcp())
        .with_env_var("USERS", "arka|ftp-Arka1|/home/arka|1000")
        .with_env_var("MIN_PORT", pasv.to_string())
        .with_env_var("MAX_PORT", (pasv + 9).to_string())
        .with_startup_timeout(Duration::from_secs(120));
    for p in pasv..pasv + 10 {
        image = image.with_mapped_port(p, p.tcp());
    }
    let container = image.start().await.expect("start vsftpd");
    phase2::wait_banner(pasv + 10, "220").await;
    phase2::exec_ok(&container, "chown -R 1000:1000 /home/arka").await;
    container
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (delfer/alpine-ftp-server)"]
async fn ftp_follows_the_contract() {
    let container = start_ftp(21600).await;
    let id = DestinationId::new();
    let pairs = [("arka/dest/ftp", "ftp-Arka1")];
    let access = Access::Ftp {
        port: Port::new(21610).unwrap(),
        user: Username::new("arka").unwrap(),
        secret: SecretRef::new("arka/dest/ftp").unwrap(),
        security: FtpSecurity::Plain,
        certificate: None,
    };
    let ftp = Arc::new(FtpConnector::new());
    let store = Arc::new(RemoteDestinationStore::new(
        id,
        Host::parse("127.0.0.1").unwrap(),
        access.clone(),
        RemotePath::new("/home/arka/backups").unwrap(),
        ftp.clone(),
        None,
        secrets(&pairs),
    ));
    let objects = RemoteObjects::new(store);
    let raw = Remote {
        fs: ftp,
        conn: resolved(id, access, &pairs),
        root: "/home/arka/backups".into(),
    };
    full_contract(&objects, &raw).await;
    drop(container);
}

// --- Docker: MinIO (S3) and rclone (WebDAV) --------------------------------------------------

/// MinIO stopped publishing its community image on Docker Hub; Chainguard builds it.
const MINIO_IMAGE: &str = "cgr.dev/chainguard/minio";

fn random_secret() -> String {
    format!("Arka-{}", uuid::Uuid::now_v7().simple())
}

async fn wait_until<F, Fut>(what: &str, mut check: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..120 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    panic!("{what} never became ready");
}

enum Cloud {
    S3(arka_engines::cloud::s3::S3Client, String),
    Dav(arka_engines::cloud::webdav::WebDavClient, String),
}

#[async_trait::async_trait]
impl Raw for Cloud {
    async fn files(&self, dir: &str) -> Vec<String> {
        let cancel = CancellationToken::new();
        let mut out = Vec::new();
        match self {
            Self::S3(c, root) => {
                let listing = c
                    .list(&format!("{root}/{dir}/"), None, &cancel)
                    .await
                    .unwrap();
                for o in listing.objects {
                    out.push(o.key.strip_prefix(&format!("{root}/")).unwrap().to_owned());
                }
            }
            Self::Dav(c, root) => {
                let mut pending = vec![format!("{root}/{dir}")];
                while let Some(d) = pending.pop() {
                    for e in c.list(&d, &cancel).await.unwrap().unwrap_or_default() {
                        if e.is_dir {
                            pending.push(e.path);
                        } else {
                            out.push(e.path.strip_prefix(&format!("{root}/")).unwrap().to_owned());
                        }
                    }
                }
            }
        }
        out.sort();
        out
    }

    async fn plant(&self, relative: &str, bytes: &[u8]) {
        let cancel = CancellationToken::new();
        match self {
            Self::S3(c, root) => c
                .put_bytes(
                    &format!("{root}/{relative}"),
                    bytes.to_vec().into(),
                    &cancel,
                )
                .await
                .unwrap(),
            Self::Dav(c, root) => {
                let path = format!("{root}/{relative}");
                let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
                c.create_dirs(dir, &cancel).await.unwrap();
                c.put_bytes(&path, bytes.to_vec().into(), &cancel)
                    .await
                    .unwrap();
            }
        }
    }
}

fn s3_client(port: u16, user: &str, password: &str) -> arka_engines::cloud::s3::S3Client {
    use arka_engines::cloud::http::{HttpClient, Origin};
    use arka_engines::cloud::s3::{S3Client, S3Config};
    S3Client::new(
        HttpClient::new(),
        S3Config {
            endpoint: Origin {
                tls: false,
                host: "127.0.0.1".into(),
                port,
            },
            base_path: String::new(),
            bucket: "arka-objects".into(),
            path_style: true,
            credentials: arka_engines::cloud::sigv4::Credentials {
                access_key: user.into(),
                secret_key: SecretString::from(password.to_owned()),
                region: "us-east-1".into(),
            },
        },
    )
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (cgr.dev/chainguard/minio)"]
async fn s3_follows_the_contract() {
    use arka_domain::storage::{AccessKeyId, BucketName, HttpsUrl, S3Provider, S3Region};
    let user = "arka-test";
    let password = random_secret();
    let container = GenericImage::new(MINIO_IMAGE, "latest")
        .with_exposed_port(9000.tcp())
        .with_env_var("MINIO_ROOT_USER", user)
        .with_env_var("MINIO_ROOT_PASSWORD", password.as_str())
        .with_cmd(["server", "/tmp/minio-data"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start minio");
    let port = container.get_host_port_ipv4(9000).await.unwrap();
    let client = s3_client(port, user, &password);
    let cancel = CancellationToken::new();
    wait_until("minio", || async {
        client.create_bucket(&cancel).await.is_ok()
    })
    .await;
    let location = DestinationLocation::S3 {
        provider: S3Provider::Minio,
        endpoint: Some(HttpsUrl::new(format!("http://127.0.0.1:{port}")).unwrap()),
        region: S3Region::new("us-east-1").unwrap(),
        bucket: BucketName::new("arka-objects").unwrap(),
        prefix: RelativePath::new("copias/arka").unwrap(),
        path_style: true,
        access_key: AccessKeyId::new(user).unwrap(),
        secret: SecretRef::new("arka/dest/s3/secret").unwrap(),
    };
    let store = |grace| {
        Arc::new(
            CloudDestinationStore::new(
                DestinationId::new(),
                &location,
                secrets(&[("arka/dest/s3/secret", &password)]),
                arka_engines::cloud::http::HttpClient::new(),
            )
            .unwrap()
            .with_abort_grace(grace),
        )
    };
    let raw = Cloud::S3(client.clone(), "copias/arka".into());
    let objects = CloudObjects::new(store(Duration::ZERO));
    full_contract(&objects, &raw).await;

    // A multipart upload a crash left under `.arka/dedup/`: invisible; kept while young,
    // aborted once older than the grace.
    let dangling_key = "copias/arka/.arka/dedup/packs/ef/ef00.pack";
    let dangling = client.create_upload(dangling_key, &cancel).await.unwrap();
    assert!(!dangling.is_empty());
    assert!(
        objects
            .list(&ObjectPrefix::dedup())
            .await
            .unwrap()
            .is_empty()
    );
    // (MinIO only lists unfinished uploads by whole key or for the whole bucket.)
    let pending = |client: arka_engines::cloud::s3::S3Client| async move {
        client
            .list_uploads("", &CancellationToken::new())
            .await
            .unwrap()
            .into_iter()
            .filter(|u| u.key.starts_with("copias/arka/"))
            .count()
    };
    assert_eq!(pending(client.clone()).await, 1);
    let patient = CloudObjects::new(store(arka_infrastructure::destinations::ABORT_GRACE));
    patient.remove_orphans().await.unwrap();
    assert_eq!(
        pending(client.clone()).await,
        1,
        "younger than 15 minutes: left alone"
    );
    assert!(objects.remove_orphans().await.unwrap() >= 1);
    assert_eq!(
        pending(client.clone()).await,
        0,
        "aborted (and the cut left none)"
    );
    // S3 listings carry dates.
    objects.put_bytes(&key(REPO), b"{}".to_vec()).await.unwrap();
    let listed = objects.list(&ObjectPrefix::dedup()).await.unwrap();
    assert!(listed[0].modified.is_some(), "{listed:?}");
    drop(container);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (rclone/rclone)"]
async fn webdav_follows_the_contract() {
    use arka_domain::storage::HttpsUrl;
    use arka_engines::cloud::http::{HttpClient, Origin};
    use arka_engines::cloud::webdav::{WebDavClient, WebDavConfig};
    let password = random_secret();
    let container = GenericImage::new("rclone/rclone", "latest")
        .with_exposed_port(8080.tcp())
        .with_cmd([
            "serve",
            "webdav",
            "/data",
            "--addr",
            ":8080",
            "--user",
            "arka",
            "--pass",
            password.as_str(),
        ])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start rclone webdav");
    let port = container.get_host_port_ipv4(8080).await.unwrap();
    let client = WebDavClient::new(
        HttpClient::new(),
        WebDavConfig {
            origin: Origin {
                tls: false,
                host: "127.0.0.1".into(),
                port,
            },
            base_path: String::new(),
            user: "arka".into(),
            password: SecretString::from(password.clone()),
        },
    );
    let cancel = CancellationToken::new();
    wait_until("rclone webdav", || async {
        client.propfind("", 0, &cancel).await.is_ok()
    })
    .await;
    let location = DestinationLocation::WebDav {
        url: HttpsUrl::new(format!("http://127.0.0.1:{port}")).unwrap(),
        root: RelativePath::new("Copias/Arka").unwrap(),
        user: Username::new("arka").unwrap(),
        secret: SecretRef::new("arka/dest/webdav/password").unwrap(),
    };
    let store = Arc::new(
        CloudDestinationStore::new(
            DestinationId::new(),
            &location,
            secrets(&[("arka/dest/webdav/password", &password)]),
            HttpClient::new(),
        )
        .unwrap(),
    );
    let objects = CloudObjects::new(store);
    full_contract(&objects, &Cloud::Dav(client, "Copias/Arka".into())).await;
    drop(container);
}
