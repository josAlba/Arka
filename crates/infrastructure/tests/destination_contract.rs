//! The `DestinationStore` contract battery (ADR-011 §4, SDD §18 "Destinos"): the same checks
//! on every implementation. *Este Mac* and the volume destinations run on temporary folders;
//! SFTP (`atmoz/sftp`) and FTP (`delfer/alpine-ftp-server`) against Docker.
//!
//! `cargo test -p arka-infrastructure --test destination_contract -- --include-ignored`
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod phase2;
mod tofu;

use arka_time::Timestamp;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use arka_application::files::ports::{Precondition, RemoteFs};
use arka_application::ports::{
    Delivery, DestinationStore, EntryMeta, ResolvedAccess, StoreError, TransferContext,
};
use arka_application::storage::ports::{
    DestinationRepository, DestinationStores, VolumeKind, VolumeWatcher,
};
use arka_application::testing::{MemoryOutbox, MemorySecretStore};
use arka_domain::catalog::RepositoryPath;
use arka_domain::inventory::{Access, FtpSecurity, Host, Port, SecretRef, SshAuth, Username};
use arka_domain::shared::{DestinationId, ServerId, Sha256};
use arka_domain::storage::{
    Destination, DestinationKind, DestinationLocation, DestinationName, FileSystemKind,
    RelativePath, VolumeUuid,
};
use arka_domain::tasks::{RemotePath, RepoSubdir};
use arka_infrastructure::connectors::{FtpConnector, SftpConnector};
use arka_infrastructure::destinations::{
    CatalogReadStore, DestinationRegistry, MountedVolumeStore, RemoteDestinationStore,
    StaticVolumeWatcher,
};
use arka_infrastructure::repository::{LocalStorage, StoreConfig, VolumeDestination};
use futures::io::AsyncReadExt;
use secrecy::SecretString;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

const SHA: &str = "9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a9f2ce41a";

/// Direct access to what a store wrote, to check it from outside (and plant leftovers).
#[async_trait::async_trait]
trait Backdoor: Send + Sync {
    async fn put(&self, relative: &str, bytes: &[u8]);
    async fn has(&self, relative: &str) -> bool;
    async fn read(&self, relative: &str) -> Option<Vec<u8>>;
}

/// A folder of this computer.
struct Folder(PathBuf);

#[async_trait::async_trait]
impl Backdoor for Folder {
    async fn put(&self, relative: &str, bytes: &[u8]) {
        let path = self.0.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    async fn has(&self, relative: &str) -> bool {
        self.0.join(relative).exists()
    }

    async fn read(&self, relative: &str) -> Option<Vec<u8>> {
        std::fs::read(self.0.join(relative)).ok()
    }
}

/// A folder of a server, through its `RemoteFs`.
struct Remote {
    fs: Arc<dyn RemoteFs>,
    conn: ResolvedAccess,
    root: String,
}

impl Remote {
    fn path(&self, relative: &str) -> RemotePath {
        RemotePath::new(format!("{}/{relative}", self.root)).unwrap()
    }
}

#[async_trait::async_trait]
impl Backdoor for Remote {
    async fn put(&self, relative: &str, bytes: &[u8]) {
        let ctx = TransferContext::detached(CancellationToken::new());
        self.fs
            .write_atomic(
                &self.conn,
                &self.path(relative),
                &EntryMeta::default(),
                Box::new(futures::io::Cursor::new(bytes.to_vec())),
                Precondition::Any,
                &ctx,
            )
            .await
            .unwrap();
    }

    async fn has(&self, relative: &str) -> bool {
        matches!(
            self.fs.stat(&self.conn, &self.path(relative)).await,
            Ok(Some(_))
        )
    }

    async fn read(&self, relative: &str) -> Option<Vec<u8>> {
        let mut reader = self
            .fs
            .read(&self.conn, &self.path(relative), None)
            .await
            .ok()?;
        let mut out = Vec::new();
        reader.read_to_end(&mut out).await.ok()?;
        Some(out)
    }
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

fn staged(dir: &Path, name: &str, bytes: &[u8]) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    path
}

/// The battery. `scans`: the store walks its repository (`RebuildCatalog`).
async fn contract(store: &dyn DestinationStore, back: &dyn Backdoor, scans: bool) {
    let staging = tempfile::tempdir().unwrap();
    let subdir = RepoSubdir::parse("web-01/db-shop").unwrap();
    let sha = Sha256::new(SHA).unwrap();
    let target = RepositoryPath::new("web-01/db-shop/2026-11-27_031500.zip").unwrap();

    // Reachable.
    assert!(store.status().await.unwrap().mounted, "status: mounted");

    // A cancelled delivery leaves nothing with the final name (nor its sidecar).
    let cancel = CancellationToken::new();
    cancel.cancel();
    let file = staged(staging.path(), "v.zip", b"PK version");
    let err = store
        .store(
            &file,
            &target,
            &sha,
            Delivery::Copy,
            &TransferContext::detached(cancel),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Io(_)), "{err:?}");
    assert!(
        !back.has(target.as_str()).await,
        "nothing before the commit"
    );
    assert!(!back.has(&format!("{target}.sha256")).await);
    // A source that cannot be read leaves nothing either.
    let missing = staging.path().join("missing.zip");
    assert!(
        store
            .store(&missing, &target, &sha, Delivery::Copy, &ctx())
            .await
            .is_err()
    );
    assert!(!back.has(target.as_str()).await);

    // Stored: visible, with its `.sha256`, readable.
    let stored = store
        .store(&file, &target, &sha, Delivery::Copy, &ctx())
        .await
        .unwrap();
    assert_eq!(stored.path, target);
    assert_eq!(stored.size.bytes(), 10);
    assert!(store.exists(&target).await.unwrap());
    let sidecar = back.read(&format!("{target}.sha256")).await.unwrap();
    assert!(String::from_utf8(sidecar).unwrap().starts_with(SHA));
    let mut reader = store.open(&target).await.unwrap();
    let mut content = Vec::new();
    reader.read_to_end(&mut content).await.unwrap();
    assert_eq!(content, b"PK version");
    // Never replaced.
    let other = staged(staging.path(), "w.zip", b"PK other");
    assert!(
        store
            .store(&other, &target, &sha, Delivery::Copy, &ctx())
            .await
            .is_err()
    );
    assert_eq!(back.read(target.as_str()).await.unwrap(), b"PK version");

    // The index next to it.
    let index = staged(staging.path(), "index.sqlite", b"SQLite");
    store
        .store_index(&index, &target, Delivery::Copy)
        .await
        .unwrap();
    assert!(
        back.has("web-01/db-shop/2026-11-27_031500.index.sqlite")
            .await
    );

    // A kill -9 left a temporary file and a sidecar without its version.
    back.put(
        "web-01/db-shop/.2026-11-28_031500.zip.arka-1-2-3.partial",
        b"half",
    )
    .await;
    back.put("web-01/db-shop/2026-11-20_031500.zip.sha256", b"x")
        .await;
    let removed = store.remove_orphans(&subdir).await.unwrap();
    assert!(removed >= 2, "removed {removed}");
    assert!(
        !back
            .has("web-01/db-shop/.2026-11-28_031500.zip.arka-1-2-3.partial")
            .await
    );
    assert!(
        !back
            .has("web-01/db-shop/2026-11-20_031500.zip.sha256")
            .await
    );
    assert!(store.exists(&target).await.unwrap(), "the version stays");
    assert!(back.has(&format!("{target}.sha256")).await);

    // Scan: the stored file is there (readable or reported as unreadable).
    if scans {
        let scan = store.scan().await.unwrap();
        let files: Vec<String> = scan
            .versions
            .iter()
            .map(|v| v.file.to_string())
            .chain(scan.unreadable.iter().map(|u| u.file.clone()))
            .collect();
        assert!(files.contains(&target.to_string()), "{files:?}");
    }

    // Deleting removes the version and its sidecars.
    store.delete(&target).await.unwrap();
    assert!(!store.exists(&target).await.unwrap());
    assert!(!back.has(&format!("{target}.sha256")).await);
    assert!(
        !back
            .has("web-01/db-shop/2026-11-27_031500.index.sqlite")
            .await
    );
    assert!(matches!(
        store.delete(&target).await,
        Err(StoreError::NotFound(_))
    ));
}

fn hex(bytes: &[u8]) -> String {
    use sha2::Digest as _;
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A version zip with its `manifest.json`, as the pipeline writes it.
fn version_zip(plan: &str) -> Vec<u8> {
    use std::io::Write as _;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("manifest.json", options).unwrap();
    zip.write_all(
        format!(
            r#"{{"format":"arka-backup","format_version":1,"run_id":"{}",
                "plan":{{"id":"{plan}","name":"shop (MySQL)"}},
                "server":{{"id":"{}","name":"web-01","host":"10.0.0.12"}},
                "kind":"database","created_at":"2026-11-26T03:15:00Z",
                "source":{{"engine":"mysql","database":"shop","tables":1,"rows":1}},
                "original_size":5000,"entries":[]}}"#,
            arka_domain::shared::RunId::new(),
            ServerId::new()
        )
        .as_bytes(),
    )
    .unwrap();
    zip.finish().unwrap().into_inner()
}

/// The sidecar index of a version.
async fn sidecar_index(version: arka_domain::shared::VersionId, plan: &str) -> Vec<u8> {
    use arka_application::ports::{IndexBackup, IndexMeta, IndexPlan, VersionIndexWriter};
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    let sink = arka_infrastructure::version_index::SqliteIndexWriter
        .create(&path)
        .await
        .unwrap();
    sink.finish(IndexMeta {
        backup: IndexBackup {
            version_id: version.to_string(),
            run_id: arka_domain::shared::RunId::new().to_string(),
            kind: "database".into(),
            ..IndexBackup::default()
        },
        plan: IndexPlan {
            id: plan.to_owned(),
            name: "shop (MySQL)".into(),
            ..IndexPlan::default()
        },
        ..IndexMeta::default()
    })
    .await
    .unwrap();
    std::fs::read(path).unwrap()
}

/// `RebuildCatalog` on a server without `.arka/catalog.json`: its folders are walked and each
/// version is described from its sidecar index or from the manifest of its zip.
async fn scans_without_a_catalog(store: &dyn DestinationStore, back: &dyn Backdoor) {
    assert!(!back.has(".arka/catalog.json").await);
    let plan = arka_domain::shared::PlanId::new().to_string();
    let version = arka_domain::shared::VersionId::new();
    let indexed = version_zip(&plan);
    back.put("web-01/db-shop/2026-11-30_031500.zip", &indexed)
        .await;
    back.put(
        "web-01/db-shop/2026-11-30_031500.zip.sha256",
        format!("{}  2026-11-30_031500.zip\n", hex(&indexed)).as_bytes(),
    )
    .await;
    back.put(
        "web-01/db-shop/2026-11-30_031500.index.sqlite",
        &sidecar_index(version, &plan).await,
    )
    .await;
    // Only the zip: its manifest, and hashed.
    let bare = version_zip(&plan);
    back.put("web-01/db-shop/2026-12-01_031500.zip", &bare)
        .await;
    back.put("web-01/db-shop/2026-12-02_031500.zip.age", b"age")
        .await;
    let scan = store.scan().await.unwrap();
    let indexed_version = scan
        .versions
        .iter()
        .find(|v| v.file.as_str() == "web-01/db-shop/2026-11-30_031500.zip")
        .expect("described from its index");
    assert_eq!(
        indexed_version.origin,
        arka_application::ops::ports::ScanOrigin::Index
    );
    assert_eq!(indexed_version.version_id, Some(version));
    assert_eq!(indexed_version.sha256.as_str(), hex(&indexed));
    let bare_version = scan
        .versions
        .iter()
        .find(|v| v.file.as_str() == "web-01/db-shop/2026-12-01_031500.zip")
        .expect("described from its manifest");
    assert_eq!(
        bare_version.origin,
        arka_application::ops::ports::ScanOrigin::Manifest
    );
    assert_eq!(bare_version.sha256.as_str(), hex(&bare));
    assert!(
        scan.unreadable
            .iter()
            .any(|u| u.file == "web-01/db-shop/2026-12-02_031500.zip.age"),
        "an encrypted copy without its catalog entry: {:?}",
        scan.unreadable
    );
}

/// Issue #27: `RebuildCatalog` over a destination that encrypts and has no catalog entry for
/// its copies. Locked, they are unreadable and marked `locked`; unlocked, they are decrypted
/// and described from their encrypted sidecar index or from the manifest of the zip.
async fn scans_encrypted_without_a_catalog(store: Arc<dyn DestinationStore>, back: &dyn Backdoor) {
    use arka_application::ops::ports::{RepositoryScan, RepositoryScanner, ScanOrigin};
    use arka_application::storage::crypto::{DestinationKeys, Encryptor};
    use arka_application::storage::testing::MemoryDestinations;

    struct OneStore(DestinationId, Arc<dyn DestinationStore>);
    #[async_trait::async_trait]
    impl DestinationStores for OneStore {
        async fn store(&self, d: &Destination) -> Result<Arc<dyn DestinationStore>, StoreError> {
            if d.id() == self.0 {
                Ok(self.1.clone())
            } else {
                Err(StoreError::Unavailable(d.name().to_string()))
            }
        }
        fn forget(&self, _destination: DestinationId) {}
        async fn wait_idle(&self, _destination: DestinationId) {}
    }
    struct Nothing;
    #[async_trait::async_trait]
    impl RepositoryScanner for Nothing {
        async fn scan(&self) -> Result<RepositoryScan, StoreError> {
            Ok(RepositoryScan::default())
        }
    }

    assert!(!back.has(".arka/catalog.json").await);
    let encryptor: Arc<dyn Encryptor> =
        Arc::new(arka_infrastructure::encryption::AgeEncryptor::new());
    let key = encryptor.new_key().await.unwrap();
    let mut d = destination(
        DestinationKind::ExternalDisk,
        DestinationLocation::Volume {
            volume: VolumeUuid::new("ENC-0001").unwrap(),
            root: RelativePath::new("Arka").unwrap(),
            share: None,
        },
    );
    d.enable_encryption(
        key.recipient.clone(),
        key.key.clone(),
        Vec::new(),
        Timestamp::now(),
    )
    .unwrap();
    let destinations = Arc::new(MemoryDestinations::new(Arc::new(MemoryOutbox::default())));
    destinations.insert(d.clone());

    // Two encrypted copies: one with its encrypted sidecar index, one with only its zip.
    let plan = arka_domain::shared::PlanId::new().to_string();
    let version = arka_domain::shared::VersionId::new();
    let work = tempfile::tempdir().unwrap();
    let seal = |name: &str, bytes: Vec<u8>| {
        let encryptor = encryptor.clone();
        let recipient = key.recipient.clone();
        let clear = work.path().join(name);
        let sealed = work.path().join(format!("{name}.age"));
        async move {
            std::fs::write(&clear, bytes).unwrap();
            encryptor
                .encrypt_file(&recipient, &clear, &sealed)
                .await
                .unwrap();
            std::fs::read(&sealed).unwrap()
        }
    };
    let indexed = version_zip(&plan);
    let indexed_sealed = seal("a.zip", indexed.clone()).await;
    let index_sealed = seal("a.index.sqlite", sidecar_index(version, &plan).await).await;
    let bare = version_zip(&plan);
    let bare_sealed = seal("b.zip", bare.clone()).await;
    back.put("web-01/db-shop/2026-12-10_031500.zip.age", &indexed_sealed)
        .await;
    back.put(
        "web-01/db-shop/2026-12-10_031500.index.sqlite.age",
        &index_sealed,
    )
    .await;
    back.put("web-01/db-shop/2026-12-11_031500.zip.age", &bare_sealed)
        .await;

    let scratch = tempfile::tempdir().unwrap();
    let keys = Arc::new(DestinationKeys::new(
        encryptor.clone(),
        secrets(&[]),
        Arc::new(arka_application::testing::FixedClock::at(Timestamp::now())),
    ));
    let scanner = arka_infrastructure::storage::DestinationsScanner::new(
        Arc::new(Nothing),
        destinations,
        Arc::new(OneStore(d.id(), store)),
    )
    .with_keys(keys.clone(), scratch.path().to_path_buf());
    // In a folder the battery already created (a server does not create it on `put`).
    let ours = |file: &str| file.contains("/db-shop/2026-12-1");

    // Locked: unreadable, saying to unlock and rebuild again.
    let scan = scanner.scan().await.unwrap();
    assert!(!scan.versions.iter().any(|v| ours(v.file.as_str())));
    let locked: Vec<_> = scan.unreadable.iter().filter(|u| ours(&u.file)).collect();
    assert_eq!(locked.len(), 2, "{:?}", scan.unreadable);
    assert!(
        locked
            .iter()
            .all(|u| u.locked && u.reason.contains("desbloquea"))
    );

    // Unlocked: described, with the SHA-256 of the clear zip and the sealed copy apart.
    keys.put(d.id(), key.identity.clone());
    let scan = scanner.scan().await.unwrap();
    assert!(
        !scan.unreadable.iter().any(|u| ours(&u.file)),
        "{:?}",
        scan.unreadable
    );
    let a = scan
        .versions
        .iter()
        .find(|v| v.file.as_str() == "web-01/db-shop/2026-12-10_031500.zip")
        .expect("described from its encrypted index");
    assert_eq!(a.origin, ScanOrigin::Index);
    assert_eq!(a.version_id, Some(version));
    assert_eq!(a.sha256.as_str(), hex(&indexed));
    assert_eq!(a.stored_size.bytes(), indexed.len() as u64);
    assert_eq!(a.destination, Some(d.id()));
    let sealed = a.sealed.as_ref().expect("an encrypted copy");
    assert_eq!(sealed.key, key.key);
    assert_eq!(sealed.sha256.as_str(), hex(&indexed_sealed));
    assert_eq!(sealed.size.bytes(), indexed_sealed.len() as u64);
    let b = scan
        .versions
        .iter()
        .find(|v| v.file.as_str() == "web-01/db-shop/2026-12-11_031500.zip")
        .expect("described from its manifest");
    assert_eq!(b.origin, ScanOrigin::Manifest);
    assert_eq!(b.plan_name.as_deref(), Some("shop (MySQL)"));
    assert_eq!(b.sha256.as_str(), hex(&bare));
    assert!(matches!(
        b.contents,
        arka_domain::catalog::ContentsSummary::Database {
            tables: 1,
            rows: 1,
            ..
        }
    ));
    assert_eq!(
        b.sealed.as_ref().map(|s| s.key.clone()),
        Some(key.key.clone())
    );
    // Nothing decrypted is left behind.
    let left: Vec<_> = walkdir_files(scratch.path());
    assert!(left.is_empty(), "{left:?}");
}

fn walkdir_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(read) = std::fs::read_dir(dir) {
        for e in read.flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walkdir_files(&p));
            } else {
                out.push(p);
            }
        }
    }
    out
}

fn usb(watcher: &StaticVolumeWatcher, uuid: &str, mount: &Path, fs: FileSystemKind) {
    let mut volume =
        StaticVolumeWatcher::volume(uuid, "USB", mount, VolumeKind::Removable).unwrap();
    volume.file_system = fs;
    watcher.mount(volume);
}

#[tokio::test]
async fn this_mac_follows_the_contract() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ArkaBackups");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&root).with_staging(dir.path().join("staging")),
    ));
    let store = VolumeDestination::new(storage);
    contract(&store, &Folder(root), true).await;
    contract_extras(&store).await;
}

#[tokio::test]
async fn a_volume_destination_follows_the_contract() {
    let mount = tempfile::tempdir().unwrap();
    let watcher = Arc::new(StaticVolumeWatcher::new());
    usb(&watcher, "1234-ABCD", mount.path(), FileSystemKind::ExFat);
    let store = Arc::new(MountedVolumeStore::new(
        VolumeUuid::new("1234-ABCD").unwrap(),
        RelativePath::new("Copias/Arka").unwrap(),
        watcher,
    ));
    let back = Folder(mount.path().join("Copias/Arka"));
    contract(&*store, &back, true).await;
    contract_extras(&*store).await;
    scans_encrypted_without_a_catalog(store.clone(), &back).await;
    cleanup_during_a_delivery(store.clone(), &back).await;
    assert!(
        mount
            .path()
            .join("Copias/Arka/.arka-repository.json")
            .is_file()
    );
    // Browsing the volume shows the folder and marks the repository.
    let entries = store.browse("Copias").await.unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e.name == "Arka" && e.is_repository && e.is_dir)
    );
}

#[tokio::test]
async fn fat32_refuses_versions_over_4_gb_before_writing() {
    let mount = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let watcher = Arc::new(StaticVolumeWatcher::new());
    usb(&watcher, "FAT-1", mount.path(), FileSystemKind::Fat32);
    let store = MountedVolumeStore::new(
        VolumeUuid::new("FAT-1").unwrap(),
        RelativePath::new("Arka").unwrap(),
        watcher,
    );
    assert_eq!(store.file_system(), Some(FileSystemKind::Fat32));
    // A sparse file: 4 GiB on paper, nothing on disk.
    let big = staging.path().join("big.zip");
    std::fs::File::create(&big)
        .unwrap()
        .set_len(FileSystemKind::FAT32_MAX_FILE + 1)
        .unwrap();
    let target = RepositoryPath::new("web-01/files-www/2026-11-27_031500.zip").unwrap();
    let err = store
        .store(
            &big,
            &target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &ctx(),
        )
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::TooLarge(_)), "{err:?}");
    assert!(!err.is_transient());
    assert!(
        !mount.path().join("Arka/web-01").exists(),
        "nothing written"
    );
}

#[tokio::test]
async fn an_unplugged_volume_is_unavailable_and_keeps_nothing_half_written() {
    let mount = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let watcher = Arc::new(StaticVolumeWatcher::new());
    usb(&watcher, "1234-ABCD", mount.path(), FileSystemKind::ExFat);
    let store = MountedVolumeStore::new(
        VolumeUuid::new("1234-ABCD").unwrap(),
        RelativePath::new("Arka").unwrap(),
        watcher.clone(),
    );
    let sha = Sha256::new(SHA).unwrap();
    let first = RepositoryPath::new("s/db-x/2026-11-27_031500.zip").unwrap();
    let second = RepositoryPath::new("s/db-x/2026-11-28_031500.zip").unwrap();
    let file = staged(staging.path(), "v.zip", b"PK one");
    store
        .store(&file, &first, &sha, Delivery::Copy, &ctx())
        .await
        .unwrap();
    // Unplugged between two deliveries.
    watcher.unmount(&VolumeUuid::new("1234-ABCD").unwrap());
    let err = store
        .store(&file, &second, &sha, Delivery::Copy, &ctx())
        .await
        .unwrap_err();
    assert!(matches!(err, StoreError::Unavailable(_)));
    assert!(err.is_transient());
    assert!(!store.status().await.unwrap().mounted);
    assert!(store.local_file(&first).is_none());
    // Plugged back somewhere else (`/Volumes/USB 1`): same destination.
    let other = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    let remount = {
        let remount = other.path().join("USB 1");
        std::os::unix::fs::symlink(mount.path(), &remount).unwrap();
        remount
    };
    // No symlinks without privileges on Windows: the same folder plays the new mount point.
    #[cfg(not(unix))]
    let remount = {
        let _ = &other;
        mount.path().to_path_buf()
    };
    usb(&watcher, "1234-ABCD", &remount, FileSystemKind::ExFat);
    assert!(store.exists(&first).await.unwrap());
    assert!(!store.exists(&second).await.unwrap());
    assert_eq!(
        store.local_file(&first).unwrap(),
        remount
            .join("Arka")
            .join("s")
            .join("db-x")
            .join("2026-11-27_031500.zip")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_destination_that_cannot_answer_is_not_a_missing_version() {
    let dir = tempfile::tempdir().unwrap();
    let mount = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let mac_root = dir.path().join("ArkaBackups");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&mac_root).with_staging(dir.path().join("staging")),
    ));
    let watcher = Arc::new(StaticVolumeWatcher::new());
    usb(&watcher, "1234-ABCD", mount.path(), FileSystemKind::ExFat);
    let registry = Arc::new(DestinationRegistry::new(
        Arc::new(VolumeDestination::new(storage)),
        watcher.clone(),
        Arc::new(MemorySecretStore::default()),
    ));
    let destinations = Arc::new(arka_application::storage::testing::MemoryDestinations::new(
        Arc::new(MemoryOutbox::default()),
    ));
    let usb_dest = destination(
        DestinationKind::UsbStick,
        DestinationLocation::Volume {
            volume: VolumeUuid::new("1234-ABCD").unwrap(),
            root: RelativePath::new("Arka").unwrap(),
            share: None,
        },
    );
    destinations.insert(usb_dest.clone());
    let store = registry.store(&usb_dest).await.unwrap();
    let target = RepositoryPath::new("s/db-x/2026-11-27_031500.zip").unwrap();
    let file = staged(staging.path(), "v.zip", b"PK usb");
    store
        .store(
            &file,
            &target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &ctx(),
        )
        .await
        .unwrap();

    // The pen drive is unplugged: it cannot say "no", so neither `exists` nor `open` turn
    // its silence into a missing version (the UI must offer a retry, not a lost copy).
    watcher.unmount(&VolumeUuid::new("1234-ABCD").unwrap());
    let reader = CatalogReadStore::new(registry.clone(), destinations.clone());
    assert!(matches!(
        reader.exists(&target).await,
        Err(StoreError::Unavailable(_))
    ));
    assert!(matches!(
        reader.open(&target).await,
        Err(StoreError::Unavailable(_))
    ));

    // Plugged back: the copy is found and read.
    usb(&watcher, "1234-ABCD", mount.path(), FileSystemKind::ExFat);
    assert!(reader.exists(&target).await.unwrap());
    let mut content = Vec::new();
    reader
        .open(&target)
        .await
        .unwrap()
        .read_to_end(&mut content)
        .await
        .unwrap();
    assert_eq!(content, b"PK usb");
}

fn destination(kind: DestinationKind, location: DestinationLocation) -> Destination {
    Destination::add(
        DestinationId::new(),
        DestinationName::new("Pendrive azul").unwrap(),
        kind,
        location,
        Timestamp::now(),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_registry_caches_stores_and_the_read_store_finds_every_copy() {
    let dir = tempfile::tempdir().unwrap();
    let mount = tempfile::tempdir().unwrap();
    let staging = tempfile::tempdir().unwrap();
    let mac_root = dir.path().join("ArkaBackups");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&mac_root).with_staging(dir.path().join("staging")),
    ));
    let watcher = Arc::new(StaticVolumeWatcher::new());
    usb(&watcher, "1234-ABCD", mount.path(), FileSystemKind::ExFat);
    let registry = Arc::new(DestinationRegistry::new(
        Arc::new(VolumeDestination::new(storage)),
        watcher.clone(),
        Arc::new(MemorySecretStore::default()),
    ));
    let destinations = Arc::new(arka_application::storage::testing::MemoryDestinations::new(
        Arc::new(MemoryOutbox::default()),
    ));
    let usb_dest = destination(
        DestinationKind::UsbStick,
        DestinationLocation::Volume {
            volume: VolumeUuid::new("1234-ABCD").unwrap(),
            root: RelativePath::new("Arka").unwrap(),
            share: None,
        },
    );
    destinations.insert(usb_dest.clone());
    let a = registry.store(&usb_dest).await.unwrap();
    let b = registry.store(&usb_dest).await.unwrap();
    assert!(Arc::ptr_eq(&a, &b), "cached");
    registry.forget(usb_dest.id());
    let c = registry.store(&usb_dest).await.unwrap();
    assert!(!Arc::ptr_eq(&a, &c), "rebuilt after forget");

    // A version only on the pen drive: the readers find it there.
    let target = RepositoryPath::new("s/db-x/2026-11-27_031500.zip").unwrap();
    let file = staged(staging.path(), "v.zip", b"PK usb");
    c.store(
        &file,
        &target,
        &Sha256::new(SHA).unwrap(),
        Delivery::Copy,
        &ctx(),
    )
    .await
    .unwrap();
    let reader = CatalogReadStore::new(registry.clone(), destinations.clone());
    assert!(reader.exists(&target).await.unwrap());
    assert_eq!(
        reader.local_file(&target).unwrap(),
        mount
            .path()
            .join("Arka")
            .join("s")
            .join("db-x")
            .join("2026-11-27_031500.zip")
    );
    let mut content = Vec::new();
    reader
        .open(&target)
        .await
        .unwrap()
        .read_to_end(&mut content)
        .await
        .unwrap();
    assert_eq!(content, b"PK usb");
    // Its status is the one of Este Mac.
    assert_eq!(reader.status().await.unwrap().root, mac_root);

    // `wait_idle` returns at once when nothing is written.
    tokio::time::timeout(Duration::from_secs(1), registry.wait_idle(usb_dest.id()))
        .await
        .unwrap();
    assert_eq!(registry.in_flight(usb_dest.id()), 0);
    // Removed destinations have no store.
    let mut removed = usb_dest.clone();
    removed.remove(0, Timestamp::now()).unwrap();
    assert!(registry.store(&removed).await.is_err());
    let _ = DestinationRepository::list(&*destinations).await.unwrap();
    let _ = watcher.mounted();
}

// --- Docker ----------------------------------------------------------------------------------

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
    let key = Some(
        tofu::trust_on_first_use(sftp.as_ref(), |key| resolved(id, access(key), &pairs))
            .await
            .0,
    );
    let store = RemoteDestinationStore::new(
        id,
        Host::parse("127.0.0.1").unwrap(),
        access(key.clone()),
        RemotePath::new("/upload/arka").unwrap(),
        sftp.clone(),
        Some(Arc::new(arka_infrastructure::space::SftpStatvfsProbe::new(
            sftp.clone(),
        ))),
        secrets(&pairs),
    );
    let back = Remote {
        fs: sftp.clone(),
        conn: resolved(id, access(key.clone()), &pairs),
        root: "/upload/arka".into(),
    };
    let store = Arc::new(store);
    contract(&*store, &back, true).await;
    scans_without_a_catalog(&*store, &back).await;
    scans_encrypted_without_a_catalog(store.clone(), &back).await;
    cleanup_during_a_delivery(store.clone(), &back).await;
    assert!(back.has(".arka-repository.json").await);
    let entries = store.browse("/upload").await.unwrap();
    assert!(entries.iter().any(|e| e.name == "arka" && e.is_repository));
    // Wrong password (to the trusted key): denied, not "unavailable". A connector of its own,
    // so the session the store above authenticated is not reused.
    drop(sftp);
    let wrong = RemoteDestinationStore::new(
        id,
        Host::parse("127.0.0.1").unwrap(),
        access(key.clone()),
        RemotePath::new("/upload/arka").unwrap(),
        Arc::new(SftpConnector::new()),
        None,
        secrets(&[("arka/dest/sftp", "nope")]),
    );
    let status = wrong.status().await;
    assert!(status.is_err(), "{status:?}");
    drop(container);
}

/// The cleanup of leftovers running over and over while a delivery goes on (the synchronizer
/// and the end of another run, issue #43) takes nothing of it: not the index delivered
/// before the version, not its temporary file, not the sidecar written first.
async fn cleanup_during_a_delivery(store: Arc<dyn DestinationStore>, back: &dyn Backdoor) {
    let staging = tempfile::tempdir().unwrap();
    let subdir = RepoSubdir::parse("web-02/files-www").unwrap();
    let target = RepositoryPath::new("web-02/files-www/2026-11-29_031500.zip").unwrap();
    let index = staged(staging.path(), "index.sqlite", b"SQLite");
    store
        .store_index(&index, &target, Delivery::Copy)
        .await
        .unwrap();
    assert_eq!(store.remove_orphans(&subdir).await.unwrap(), 0);
    let file = staged(staging.path(), "v.zip", &vec![5u8; 8 * 1024 * 1024]);
    let cleaner = {
        let (store, subdir) = (store.clone(), subdir.clone());
        tokio::spawn(async move {
            let mut removed = 0;
            for _ in 0..40 {
                removed += store.remove_orphans(&subdir).await.unwrap();
            }
            removed
        })
    };
    let sha = Sha256::new(SHA).unwrap();
    let stored = store
        .store(&file, &target, &sha, Delivery::Copy, &ctx())
        .await;
    assert_eq!(cleaner.await.unwrap(), 0, "nothing of the delivery removed");
    stored.unwrap();
    assert!(back.has(target.as_str()).await);
    assert!(back.has(&format!("{target}.sha256")).await);
    assert!(
        back.has("web-02/files-www/2026-11-29_031500.index.sqlite")
            .await
    );
    // A real leftover still goes.
    back.put("web-02/files-www/.crash.zip.arka-9.partial", b"x")
        .await;
    assert_eq!(store.remove_orphans(&subdir).await.unwrap(), 1);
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
    let container = start_ftp(21500).await;
    let id = DestinationId::new();
    let pairs = [("arka/dest/ftp", "ftp-Arka1")];
    let access = Access::Ftp {
        port: Port::new(21510).unwrap(),
        user: Username::new("arka").unwrap(),
        secret: SecretRef::new("arka/dest/ftp").unwrap(),
        security: FtpSecurity::Plain,
        certificate: None,
    };
    let ftp = Arc::new(FtpConnector::new());
    let store = RemoteDestinationStore::new(
        id,
        Host::parse("127.0.0.1").unwrap(),
        access.clone(),
        RemotePath::new("/home/arka/backups").unwrap(),
        ftp.clone(),
        Some(Arc::new(arka_infrastructure::space::FtpAvblProbe::new(
            ftp.clone(),
        ))),
        secrets(&pairs),
    );
    let back = Remote {
        fs: ftp,
        conn: resolved(id, access, &pairs),
        root: "/home/arka/backups".into(),
    };
    let store = Arc::new(store);
    contract(&*store, &back, true).await;
    scans_without_a_catalog(&*store, &back).await;
    scans_encrypted_without_a_catalog(store.clone(), &back).await;
    cleanup_during_a_delivery(store.clone(), &back).await;
    drop(container);
}

/// MinIO stopped publishing its community image on Docker Hub (`minio/minio` cannot be
/// pulled any more); Chainguard builds the same server (arm64 and amd64, no login).
const MINIO_IMAGE: &str = "cgr.dev/chainguard/minio";

// --- Cloud: MinIO for S3, rclone's WebDAV server --------------------------------

/// A random secret generated for this run (never a fixed credential).
fn random_secret() -> String {
    format!("Arka-{}", uuid::Uuid::now_v7().simple())
}

/// The object store seen through the engine clients, to check and plant from outside.
enum Cloud {
    S3(arka_engines::cloud::s3::S3Client, String),
    Dav(arka_engines::cloud::webdav::WebDavClient, String),
}

impl Cloud {
    fn path(&self, relative: &str) -> String {
        match self {
            Self::S3(_, root) | Self::Dav(_, root) => format!("{root}/{relative}"),
        }
    }
}

#[async_trait::async_trait]
impl Backdoor for Cloud {
    async fn put(&self, relative: &str, bytes: &[u8]) {
        let cancel = CancellationToken::new();
        let path = self.path(relative);
        match self {
            Self::S3(c, _) => c
                .put_bytes(&path, bytes.to_vec().into(), &cancel)
                .await
                .unwrap(),
            Self::Dav(c, _) => {
                let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
                c.create_dirs(dir, &cancel).await.unwrap();
                c.put_bytes(&path, bytes.to_vec().into(), &cancel)
                    .await
                    .unwrap();
            }
        }
    }

    async fn has(&self, relative: &str) -> bool {
        let cancel = CancellationToken::new();
        let path = self.path(relative);
        match self {
            Self::S3(c, _) => c.head(&path, &cancel).await.unwrap().is_some(),
            Self::Dav(c, _) => c.stat(&path, &cancel).await.unwrap().is_some(),
        }
    }

    async fn read(&self, relative: &str) -> Option<Vec<u8>> {
        let cancel = CancellationToken::new();
        let path = self.path(relative);
        let bytes = match self {
            Self::S3(c, _) => c.get_bytes(&path, 1 << 20, &cancel).await.unwrap(),
            Self::Dav(c, _) => c.get_bytes(&path, 1 << 20, &cancel).await.unwrap(),
        };
        bytes.map(|b| b.to_vec())
    }
}

/// Meta files and checksum honesty, on top of [`contract`]: `.arka/` round trip and a
/// checksum that, when given, is the SHA-256 of the stored bytes (never the sidecar's).
async fn contract_extras(store: &dyn DestinationStore) {
    use sha2::Digest as _;
    assert_eq!(store.read_meta("snapshots/none.json").await.unwrap(), None);
    store
        .write_meta("snapshots/a.json", b"{\"a\":1}".to_vec())
        .await
        .unwrap();
    store
        .write_meta("snapshots/a.json", b"{\"a\":2}".to_vec())
        .await
        .unwrap();
    assert_eq!(
        store.read_meta("snapshots/a.json").await.unwrap().unwrap(),
        b"{\"a\":2}"
    );
    store.remove_meta("snapshots/a.json").await.unwrap();
    store.remove_meta("snapshots/a.json").await.unwrap();
    assert_eq!(store.read_meta("snapshots/a.json").await.unwrap(), None);
    assert!(store.write_meta("../escape", vec![]).await.is_err());

    let staging = tempfile::tempdir().unwrap();
    let content = b"PK checksum honesty";
    let file = staged(staging.path(), "c.zip", content);
    let target = RepositoryPath::new("web-01/db-sum/2026-11-27_031500.zip").unwrap();
    store
        .store(
            &file,
            &target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &ctx(),
        )
        .await
        .unwrap();
    if let Some(sum) = store.checksum(&target).await.unwrap() {
        let actual: String = sha2::Sha256::digest(content)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(sum.as_str(), actual, "the checksum is the stored bytes'");
    }
    store.delete(&target).await.unwrap();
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

pub(crate) async fn start_minio(user: &str, password: &str) -> (ContainerAsync<GenericImage>, u16) {
    let container = GenericImage::new(MINIO_IMAGE, "latest")
        .with_exposed_port(9000.tcp())
        .with_env_var("MINIO_ROOT_USER", user)
        .with_env_var("MINIO_ROOT_PASSWORD", password)
        .with_cmd(["server", "/tmp/minio-data"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start minio");
    let port = container.get_host_port_ipv4(9000).await.unwrap();
    (container, port)
}

fn s3_location(port: u16, user: &str, prefix: &str) -> DestinationLocation {
    use arka_domain::storage::{AccessKeyId, BucketName, HttpsUrl, S3Provider, S3Region};
    DestinationLocation::S3 {
        provider: S3Provider::Minio,
        endpoint: Some(HttpsUrl::new(format!("http://127.0.0.1:{port}")).unwrap()),
        region: S3Region::new("us-east-1").unwrap(),
        bucket: BucketName::new("arka-copies").unwrap(),
        prefix: RelativePath::new(prefix).unwrap(),
        path_style: true,
        access_key: AccessKeyId::new(user).unwrap(),
        secret: SecretRef::new("arka/dest/s3/secret").unwrap(),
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
            bucket: "arka-copies".into(),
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
    use arka_infrastructure::destinations::CloudDestinationStore;
    let user = "arka-test";
    let password = random_secret();
    let (container, port) = start_minio(user, &password).await;
    let client = s3_client(port, user, &password);
    let cancel = CancellationToken::new();
    wait_until("minio", || async {
        client.create_bucket(&cancel).await.is_ok()
    })
    .await;
    let id = DestinationId::new();
    let store = CloudDestinationStore::new(
        id,
        &s3_location(port, user, "copias/arka"),
        secrets(&[("arka/dest/s3/secret", &password)]),
        arka_engines::cloud::http::HttpClient::new(),
    )
    .unwrap()
    .with_abort_grace(Duration::ZERO);
    let back = Cloud::S3(client.clone(), "copias/arka".into());
    // An upload a crash left unfinished: invisible, and aborted with the orphans.
    let dangling = client
        .create_upload("copias/arka/web-01/db-shop/2026-11-29_031500.zip", &cancel)
        .await
        .unwrap();
    assert!(!dangling.is_empty());
    contract(&store, &back, true).await;
    assert!(
        client
            .list_uploads("copias/arka/web-01/db-shop/", &cancel)
            .await
            .unwrap()
            .is_empty(),
        "unfinished uploads aborted"
    );
    contract_extras(&store).await;
    assert!(back.has(".arka-repository.json").await);
    // Status: reachable, and object storage reports no free space.
    let status = store.status().await.unwrap();
    assert!(status.mounted);
    assert_eq!(status.total.bytes(), 0);
    assert_eq!(store.free_space().await.unwrap().bytes(), u64::MAX);
    // A single PutObject keeps its SHA-256: the checksum is real.
    let staging = tempfile::tempdir().unwrap();
    let small = staged(staging.path(), "s.zip", b"PK small");
    let target = RepositoryPath::new("web-01/db-x/2026-11-27_031500.zip").unwrap();
    store
        .store(
            &small,
            &target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &ctx(),
        )
        .await
        .unwrap();
    assert!(
        store.checksum(&target).await.unwrap().is_some(),
        "MinIO keeps x-amz-checksum-sha256"
    );
    // A multipart upload (3 parts) streamed with progress, then read back whole.
    let big_bytes: Vec<u8> = (0..(17 * 1024 * 1024 + 123))
        .map(|i| (i % 251) as u8)
        .collect();
    let big = staged(staging.path(), "big.zip", &big_bytes);
    let seen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let progress = {
        let seen = seen.clone();
        TransferContext::new(CancellationToken::new(), move |t| {
            seen.fetch_max(t.bytes, std::sync::atomic::Ordering::Relaxed);
        })
    };
    let big_target = RepositoryPath::new("web-01/files-www/2026-11-27_031500.zip").unwrap();
    store
        .store(
            &big,
            &big_target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &progress,
        )
        .await
        .unwrap();
    assert_eq!(
        seen.load(std::sync::atomic::Ordering::Relaxed),
        big_bytes.len() as u64
    );
    let mut read = Vec::new();
    store
        .open(&big_target)
        .await
        .unwrap()
        .read_to_end(&mut read)
        .await
        .unwrap();
    assert_eq!(read, big_bytes, "streamed back intact");
    assert_eq!(
        store.checksum(&big_target).await.unwrap(),
        None,
        "multipart: no full-object checksum"
    );
    // A cancelled multipart upload leaves neither the object nor an unfinished upload.
    let cancel_now = CancellationToken::new();
    let cancelled_target = RepositoryPath::new("web-01/files-www/2026-11-28_031500.zip").unwrap();
    let trigger = cancel_now.clone();
    let cancelling = TransferContext::new(cancel_now, move |t| {
        if t.bytes > 0 {
            trigger.cancel();
        }
    });
    assert!(
        store
            .store(
                &big,
                &cancelled_target,
                &Sha256::new(SHA).unwrap(),
                Delivery::Copy,
                &cancelling
            )
            .await
            .is_err()
    );
    assert!(!store.exists(&cancelled_target).await.unwrap());
    assert!(
        client
            .list_uploads("copias/arka/web-01/files-www/", &cancel)
            .await
            .unwrap()
            .is_empty(),
        "the cancelled upload was aborted"
    );
    // Browse the bucket: the prefix folder, marked as a repository.
    let entries = store.browse("copias").await.unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e.name == "arka" && e.is_repository && e.is_dir),
        "{entries:?}"
    );
    // Wrong secret: denied (permanent), not unavailable.
    let wrong = CloudDestinationStore::new(
        id,
        &s3_location(port, user, "copias/arka"),
        secrets(&[("arka/dest/s3/secret", "nope-nope-nope")]),
        arka_engines::cloud::http::HttpClient::new(),
    )
    .unwrap();
    let err = wrong.status().await.unwrap_err();
    assert!(matches!(err, StoreError::Denied(_)), "{err:?}");
    // A bucket that does not exist: denied too.
    let mut missing = s3_location(port, user, "arka");
    if let DestinationLocation::S3 { bucket, .. } = &mut missing {
        *bucket = arka_domain::storage::BucketName::new("no-such-bucket").unwrap();
    }
    let missing = CloudDestinationStore::new(
        id,
        &missing,
        secrets(&[("arka/dest/s3/secret", &password)]),
        arka_engines::cloud::http::HttpClient::new(),
    )
    .unwrap();
    assert!(matches!(missing.status().await, Err(StoreError::Denied(_))));
    drop(container);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (rclone/rclone)"]
async fn webdav_follows_the_contract() {
    use arka_domain::storage::HttpsUrl;
    use arka_engines::cloud::http::{HttpClient, Origin};
    use arka_engines::cloud::webdav::{WebDavClient, WebDavConfig};
    use arka_infrastructure::destinations::CloudDestinationStore;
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
    let store = CloudDestinationStore::new(
        DestinationId::new(),
        &location,
        secrets(&[("arka/dest/webdav/password", &password)]),
        HttpClient::new(),
    )
    .unwrap();
    let back = Cloud::Dav(client.clone(), "Copias/Arka".into());
    contract(&store, &back, true).await;
    contract_extras(&store).await;
    assert!(back.has(".arka-repository.json").await);
    assert!(store.status().await.unwrap().mounted);
    // A bigger file streamed, read back whole.
    let staging = tempfile::tempdir().unwrap();
    let bytes: Vec<u8> = (0..(3 * 1024 * 1024 + 7))
        .map(|i| (i % 253) as u8)
        .collect();
    let file = staged(staging.path(), "big.zip", &bytes);
    let target = RepositoryPath::new("web-01/files-www/2026-11-27_031500.zip").unwrap();
    store
        .store(
            &file,
            &target,
            &Sha256::new(SHA).unwrap(),
            Delivery::Copy,
            &ctx(),
        )
        .await
        .unwrap();
    let mut read = Vec::new();
    store
        .open(&target)
        .await
        .unwrap()
        .read_to_end(&mut read)
        .await
        .unwrap();
    assert_eq!(read, bytes);
    assert_eq!(
        store.checksum(&target).await.unwrap(),
        None,
        "WebDAV keeps no checksum"
    );
    // No temporary file left next to it.
    let left = client
        .list("Copias/Arka/web-01/files-www", &cancel)
        .await
        .unwrap()
        .unwrap();
    assert!(
        left.iter().all(|e| !e.path.ends_with(".partial")),
        "{left:?}"
    );
    let entries = store.browse("Copias").await.unwrap();
    assert!(entries.iter().any(|e| e.name == "Arka" && e.is_repository));
    // Wrong password: denied.
    let wrong = CloudDestinationStore::new(
        DestinationId::new(),
        &location,
        secrets(&[("arka/dest/webdav/password", "nope")]),
        HttpClient::new(),
    )
    .unwrap();
    assert!(matches!(wrong.status().await, Err(StoreError::Denied(_))));
    drop(container);
}
