//! A deduplicated repository in a destination that encrypts (ADR-013 §4, SDD §16.4)
//! through [`DedupService`]: copies are written **without the password** (everything for
//! the public key of the destination), read back once it is unlocked (password or
//! recovery key) with the same SHA-256, recovered by another Arka that only has the
//! destination, kept readable across a rotation of the key of the destination and a new
//! deduplication key (another epoch), compacted, and nothing in the destination shows a
//! file name or a byte of content in clear. Every object opens with plain `age`.
//!
//! Reads run twice: in place on a volume, and by byte ranges (like a remote destination),
//! where only the chunks of `age` that hold each blob are fetched and decrypted.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod tofu;

use arka_time::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ports::{
    ArchiveEntryKind, ArchiveError, DestinationStore, IndexBackup, IndexFile, IndexFileKind,
    IndexFileStatus, IndexMeta, StoreError, TransferContext,
};
use arka_application::storage::crypto::{
    Credential, DestinationKeys, Encryptor, IDENTITY_FILE, RECOVERY_FILE, UnlockedIdentity,
};
use arka_application::storage::dedup::{
    DedupOpenError, DedupRepositories, DedupWriteRequest, DedupWriter,
};
use arka_application::storage::objects::{
    LockOwner, ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
use arka_application::storage::ports::DestinationStores;
use arka_application::testing::MemorySecretStore;
use arka_domain::catalog::{DedupStats, RepositoryPath};
use arka_domain::shared::{DestinationId, PlanId, RunId, Sha256, VersionId};
use arka_domain::storage::{Destination, DestinationName};
use arka_infrastructure::dedup::{DedupService, DedupServiceDeps, KeychainDedupKeys};
use arka_infrastructure::destinations::{DestinationRegistry, ObjectLocks, StaticVolumeWatcher};
use arka_infrastructure::encryption::AgeEncryptor;
use arka_infrastructure::repository::{LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::scheduling::DestinationLocks;
use arka_infrastructure::system::SystemClock;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncReadExt};
use secrecy::{ExposeSecret, SecretString};
use sha2::Digest;
use tokio_util::sync::CancellationToken;

const PASSWORD: &str = "una contraseña larga de pruebas";
/// Content that must never be seen in clear in the destination.
const SECRET_TEXT: &str = "CONTENIDO-CONFIDENCIAL-DE-PRUEBA";
/// A file name that must never be seen in clear in the destination.
const SECRET_NAME: &str = "nominas-confidenciales.txt";

/// The objects of a destination without paths on this computer: every read goes through
/// byte ranges, like a server or a bucket.
struct Ranged(Arc<dyn RepositoryObjects>);

#[async_trait]
impl RepositoryObjects for Ranged {
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        self.0.put(key, file, ctx).await
    }
    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        self.0.put_bytes(key, bytes).await
    }
    async fn get(
        &self,
        key: &ObjectKey,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.0.get(key, ctx).await
    }
    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        assert!(
            !key.as_str().ends_with(".pack.age") || len <= 4 * 1024 * 1024,
            "a blob never needs the whole encrypted pack ({len} bytes of {key})"
        );
        self.0.get_range(key, offset, len, ctx).await
    }
    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError> {
        self.0.stat(key).await
    }
    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError> {
        self.0.list(prefix).await
    }
    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError> {
        self.0.delete(key).await
    }
    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        self.0.remove_orphans().await
    }
}

struct Stores {
    registry: Arc<DestinationRegistry>,
    ranged: bool,
    /// The repository lives in a server or a bucket instead of the folder.
    remote: Option<Arc<dyn RepositoryObjects>>,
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
        if let Some(remote) = &self.remote {
            return Ok(remote.clone());
        }
        let inner = self.registry.objects(destination).await?;
        Ok(if self.ranged {
            Arc::new(Ranged(inner))
        } else {
            inner
        })
    }
}

/// One installation of Arka: its keychain, its local cache and its unlocked identities.
struct Arka {
    service: DedupService,
    keys: Arc<DestinationKeys>,
    dedup_keys: Arc<KeychainDedupKeys>,
    registry: Arc<DestinationRegistry>,
}

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    encryptor: Arc<AgeEncryptor>,
    destination: Destination,
    /// The identity of the destination (every key, newest first).
    identity: UnlockedIdentity,
    recovery: SecretString,
    ranged: bool,
    remote: Option<Arc<dyn RepositoryObjects>>,
}

impl Fixture {
    async fn new(ranged: bool) -> Self {
        Self::over(ranged, None).await
    }

    async fn over(ranged: bool, remote: Option<Arc<dyn RepositoryObjects>>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("ArkaBackups");
        let encryptor = Arc::new(AgeEncryptor::with_work_factor(2));
        let key = encryptor.new_key().await.unwrap();
        let mut destination =
            Destination::this_mac(DestinationName::new("Este Mac").unwrap(), Timestamp::now());
        destination
            .enable_encryption(
                key.recipient.clone(),
                key.key.clone(),
                Vec::new(),
                Timestamp::now(),
            )
            .unwrap();
        let recovery = encryptor.recovery_key();
        let f = Self {
            dir,
            root,
            encryptor,
            destination,
            identity: key.identity,
            recovery,
            ranged,
            remote,
        };
        f.write_identity().await;
        f
    }

    fn registry(&self) -> Arc<DestinationRegistry> {
        let storage = Arc::new(LocalStorage::new(
            StoreConfig::new(&self.root).with_staging(self.dir.path().join("staging")),
        ));
        Arc::new(DestinationRegistry::new(
            Arc::new(VolumeDestination::new(storage)),
            Arc::new(StaticVolumeWatcher::new()),
            Arc::new(MemorySecretStore::default()),
        ))
    }

    /// The identity files of the destination (SDD §16.1), for the current identity.
    async fn write_identity(&self) {
        let store = self.registry().store(&self.destination).await.unwrap();
        let by_password = self
            .encryptor
            .seal_identity(&self.identity, &SecretString::from(PASSWORD))
            .await
            .unwrap();
        let recovery = self
            .encryptor
            .normalize_recovery_key(&self.recovery)
            .unwrap();
        let by_recovery = self
            .encryptor
            .seal_identity(&self.identity, &recovery)
            .await
            .unwrap();
        store.write_meta(RECOVERY_FILE, by_recovery).await.unwrap();
        store.write_meta(IDENTITY_FILE, by_password).await.unwrap();
    }

    /// A new installation of Arka over this destination (`name`: its cache folder).
    fn arka(&self, name: &str) -> Arka {
        self.arka_with(name, Arc::new(MemorySecretStore::default()))
    }

    /// Another installation over the same destination that shares the keychain (and so the
    /// deduplication key) but has its own cache folder.
    fn arka_with(&self, name: &str, secrets: Arc<MemorySecretStore>) -> Arka {
        let registry = self.registry();
        let keys = Arc::new(DestinationKeys::new(
            self.encryptor.clone(),
            secrets.clone(),
            Arc::new(SystemClock),
        ));
        let dedup_keys = Arc::new(KeychainDedupKeys::new(secrets));
        let service = DedupService::new(DedupServiceDeps {
            stores: Arc::new(Stores {
                registry: registry.clone(),
                ranged: self.ranged,
                remote: self.remote.clone(),
            }),
            destination_locks: Arc::new(DestinationLocks::default()),
            repository_locks: Arc::new(ObjectLocks),
            owner: LockOwner {
                install_id: format!("install-{name}"),
                host: format!("Mac {name}"),
            },
            cache_root: self.dir.path().join(format!("cache-{name}")),
            keys: dedup_keys.clone(),
            destination_keys: Some(keys.clone()),
            clock: Arc::new(SystemClock),
        });
        Arka {
            service,
            keys,
            dedup_keys,
            registry,
        }
    }
}

impl Arka {
    async fn unlock(&self, f: &Fixture, credential: Credential) {
        let store = self.registry.store(&f.destination).await.unwrap();
        self.keys
            .unlock(&f.destination, &*store, &credential, false)
            .await
            .unwrap();
        self.service.adopt_key(&f.destination).await.unwrap();
    }
}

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

type Files = BTreeMap<String, Vec<u8>>;

fn source() -> Files {
    let mut files = BTreeMap::new();
    files.insert("big.bin".to_owned(), noise(3, 12 * 1024 * 1024));
    files.insert(
        format!("rrhh/{SECRET_NAME}"),
        SECRET_TEXT.repeat(4000).into_bytes(),
    );
    files.insert("dir/b.bin".to_owned(), noise(9, 700_000));
    files.insert("dir/empty".to_owned(), Vec::new());
    files
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

fn meta(run: RunId) -> IndexMeta {
    IndexMeta {
        backup: IndexBackup {
            version_id: VersionId::new().to_string(),
            run_id: run.to_string(),
            created_at: Some(Timestamp::now()),
            kind: "files".into(),
            format_version: 3,
            ..IndexBackup::default()
        },
        ..IndexMeta::default()
    }
}

struct Written {
    run: RunId,
    /// The clear name (the file of the version).
    tree: RepositoryPath,
    /// The tree as stored (`.age`).
    stored: RepositoryPath,
    sha256: Sha256,
    stats: DedupStats,
}

async fn begin(
    arka: &Arka,
    f: &Fixture,
    plan: PlanId,
    previous: Option<(VersionId, RepositoryPath)>,
) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
    let run = RunId::new();
    arka.service
        .begin_write(
            &f.destination,
            DedupWriteRequest {
                run,
                plan,
                previous,
                staging: f.dir.path().join("staging").join(run.to_string()),
                cancel: CancellationToken::new(),
            },
        )
        .await
}

/// Writes `files` (reusing what the previous tree allows), as a plan would.
async fn write(
    arka: &Arka,
    f: &Fixture,
    plan: PlanId,
    files: &Files,
    previous: Option<(VersionId, RepositoryPath)>,
    name: &str,
) -> Written {
    let mut writer = begin(arka, f, plan, previous).await.unwrap();
    for (path, bytes) in files {
        let mut row = IndexFile::new(path, IndexFileKind::File, IndexFileStatus::Stored);
        row.size = bytes.len() as u64;
        row.mtime = Some(Timestamp::now() - SignedDuration::from_hours(1));
        if writer
            .previous(path)
            .is_some_and(|p| p.size.bytes() == bytes.len() as u64)
        {
            writer.reuse(row, None).await.unwrap();
        } else {
            let data: Box<dyn AsyncRead + Unpin + Send> =
                Box::new(futures::io::Cursor::new(bytes.clone()));
            let added = writer.add_file(row, None, data, &ctx()).await.unwrap();
            assert_eq!(added.sha256, sha(bytes));
        }
    }
    writer.finish_packs(&ctx()).await.unwrap();
    writer.verify().await.unwrap();
    let target = RepositoryPath::new(format!("web-01/files-www/{name}.tree.zst")).unwrap();
    let run = RunId::new();
    let committed = writer.commit(meta(run), &target, &ctx()).await.unwrap();
    assert_eq!(
        committed.file,
        target.sealed(),
        "the tree is stored encrypted"
    );
    assert_eq!(
        committed.key.as_ref(),
        Some(&f.destination.encryption().unwrap().key)
    );
    assert_ne!(committed.sha256, committed.stored_sha256);
    if f.remote.is_none() {
        let stored = std::fs::read(f.root.join(committed.file.as_str())).unwrap();
        assert_eq!(sha(&stored), committed.stored_sha256.as_str());
        let sidecar =
            std::fs::read_to_string(f.root.join(format!("{}.sha256", committed.file))).unwrap();
        assert!(
            sidecar.starts_with(committed.stored_sha256.as_str()),
            "{sidecar}"
        );
    }
    Written {
        run,
        tree: target,
        stored: committed.file,
        sha256: committed.sha256,
        stats: committed.stats,
    }
}

async fn read_back(
    arka: &Arka,
    f: &Fixture,
    tree: &RepositoryPath,
    sha256: &Sha256,
) -> Result<Files, ArchiveError> {
    let entries = arka
        .service
        .open_version(&f.destination, tree, sha256, &ctx())
        .await?;
    let mut out = BTreeMap::new();
    for (i, e) in entries.entries().iter().enumerate() {
        if e.kind != ArchiveEntryKind::File {
            continue;
        }
        let mut reader = entries.read(i).await?;
        let mut bytes = Vec::new();
        reader
            .read_to_end(&mut bytes)
            .await
            .map_err(|e| ArchiveError::Io(e.to_string()))?;
        out.insert(e.path.strip_prefix("files/").unwrap().to_owned(), bytes);
    }
    Ok(out)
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

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack.windows(needle.len()).any(|w| w == needle)
}

/// Nothing of `.arka/dedup/` nor the trees is in clear but `repo.json`, `RECOVERY.md` and
/// the locks; no file name and no content can be read.
fn assert_nothing_in_clear(f: &Fixture) {
    let dedup = f.root.join(".arka/dedup");
    let mut seen = 0;
    for path in files_under(&f.root) {
        let rel = path
            .strip_prefix(&f.root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            !contains(&bytes, SECRET_TEXT.as_bytes()),
            "{rel} holds content in clear"
        );
        assert!(
            !contains(&bytes, SECRET_NAME.as_bytes()),
            "{rel} holds a file name in clear"
        );
        assert!(
            !contains(&bytes, b"rrhh/"),
            "{rel} holds a folder name in clear"
        );
        if path.starts_with(&dedup) {
            let clear = rel.ends_with("repo.json")
                || rel.ends_with("RECOVERY.md")
                || rel.contains("/locks/");
            if !clear {
                assert!(rel.ends_with(".age"), "{rel} is not encrypted");
                assert!(bytes.starts_with(b"age-encryption.org/v1\n"), "{rel}");
                seen += 1;
            }
        } else if rel.contains(".tree.zst") && !rel.ends_with(".sha256") {
            assert!(rel.ends_with(".tree.zst.age"), "{rel} is not encrypted");
            assert!(bytes.starts_with(b"age-encryption.org/v1\n"), "{rel}");
        }
    }
    assert!(seen >= 3, "key.age, packs and segments: {seen}");
    let repo: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dedup.join("repo.json")).unwrap()).unwrap();
    assert_eq!(repo["encrypted"], true);
}

fn locked(result: Result<Files, ArchiveError>) -> bool {
    matches!(result, Err(ArchiveError::Locked(_)))
}

async fn copies_without_the_password_and_reads_after_unlocking(ranged: bool) {
    let f = Fixture::new(ranged).await;
    let arka = f.arka("a");
    let plan = PlanId::new();
    let files = source();
    // Copying never needs the password.
    let v1 = write(&arka, &f, plan, &files, None, "v1").await;
    assert_eq!(v1.stats.files_read(), files.len() as u64);
    assert_nothing_in_clear(&f);
    assert!(
        locked(read_back(&arka, &f, &v1.tree, &v1.sha256).await),
        "locked: destination_locked"
    );

    // The second copy, still locked, reuses what did not change (the previous tree is in
    // the local cache) and stores nothing twice.
    let v2 = write(
        &arka,
        &f,
        plan,
        &files,
        Some((VersionId::new(), v1.tree.clone())),
        "v2",
    )
    .await;
    assert_eq!(v2.stats.files_reused(), files.len() as u64);
    assert_eq!(v2.stats.chunks_new(), 0);

    // Unlocked with the password: the same bytes, file by file.
    arka.unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    assert_eq!(
        read_back(&arka, &f, &v1.tree, &v1.sha256).await.unwrap(),
        files
    );
    // The stored name works too.
    assert_eq!(
        read_back(&arka, &f, &v2.stored, &v2.sha256).await.unwrap(),
        files
    );
    // A tree that does not match the registry is refused.
    assert!(matches!(
        read_back(&arka, &f, &v1.tree, &v2.stats_sha()).await,
        Err(ArchiveError::Corrupt(_))
    ));

    // Locked again; the recovery key opens it as well.
    arka.keys.forget(f.destination.id());
    assert!(locked(read_back(&arka, &f, &v2.tree, &v2.sha256).await));
    arka.unlock(&f, Credential::RecoveryKey(f.recovery.clone()))
        .await;
    assert_eq!(
        read_back(&arka, &f, &v2.tree, &v2.sha256).await.unwrap(),
        files
    );
    assert_nothing_in_clear(&f);
}

impl Written {
    /// A SHA-256 that is not the one of this tree.
    fn stats_sha(&self) -> Sha256 {
        Sha256::new("0".repeat(64)).unwrap()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copies_without_the_password_and_restores_after_unlocking_in_place() {
    copies_without_the_password_and_reads_after_unlocking(false).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn copies_without_the_password_and_restores_after_unlocking_by_ranges() {
    copies_without_the_password_and_reads_after_unlocking(true).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_arka_recovers_the_versions_and_the_key_by_unlocking() {
    let f = Fixture::new(true).await;
    let first = f.arka("first");
    let plan = PlanId::new();
    let files = source();
    let v1 = write(&first, &f, plan, &files, None, "v1").await;
    let key = first.dedup_keys.current().await.unwrap().unwrap();

    // Another computer: no deduplication key, no cache, nothing unlocked.
    let other = f.arka("other");
    assert!(locked(read_back(&other, &f, &v1.tree, &v1.sha256).await));
    let refused = begin(&other, &f, plan, None).await;
    assert!(
        matches!(refused, Err(DedupOpenError::KeyLocked)),
        "without the key, the copy asks to unlock once"
    );
    assert!(other.dedup_keys.current().await.unwrap().is_none());

    // Unlocking brings the key of `key.age` back to its keychain.
    other
        .unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    let adopted = other.dedup_keys.current().await.unwrap().unwrap();
    assert_eq!(adopted.key_id(), key.key_id(), "the same epoch");
    assert_eq!(
        read_back(&other, &f, &v1.tree, &v1.sha256).await.unwrap(),
        files
    );

    // Its copies deduplicate against the first Arka's: nothing new.
    let v2 = write(&other, &f, plan, &files, None, "v2").await;
    assert_eq!(v2.stats.files_read(), files.len() as u64);
    assert_eq!(v2.stats.chunks_new(), 0, "same key: same chunk ids");
    // Even locked again, the next one goes on without the password.
    other.keys.forget(f.destination.id());
    let v3 = write(
        &other,
        &f,
        plan,
        &files,
        Some((VersionId::new(), v2.tree.clone())),
        "v3",
    )
    .await;
    assert_eq!(v3.stats.files_reused(), files.len() as u64);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_key_age_sealed_by_someone_else_is_refused() {
    let f = Fixture::new(false).await;
    let first = f.arka("first");
    // Unlocked once: this installation keeps the MAC key and authenticates `key.age`.
    first
        .unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    let files = source();
    write(&first, &f, PlanId::new(), &files, None, "v1").await;
    let dedup = f.root.join(".arka/dedup");
    let mac = std::fs::read_to_string(dedup.join("key.age.mac")).unwrap();
    assert_eq!(mac.trim().len(), 64);
    let genuine = std::fs::read(dedup.join("key.age")).unwrap();
    let ours = first.dedup_keys.current().await.unwrap().unwrap();

    // Anyone who writes to the destination can seal a key of their own to its public key.
    let recipient = f.destination.encryption().unwrap().recipient.clone();
    let mut forged = arka_dedup::repo::KeyFile::default();
    forged.push(&arka_dedup::DedupKey::from_bytes([7; 32]), Timestamp::now());
    let sealed = f
        .encryptor
        .encrypt_bytes(&recipient, forged.to_json().unwrap())
        .await
        .unwrap();
    std::fs::write(dedup.join("key.age"), sealed).unwrap();

    // Another Arka unlocks the destination: the forged key is refused, not adopted.
    let other = f.arka("other");
    let store = other.registry.store(&f.destination).await.unwrap();
    other
        .keys
        .unlock(
            &f.destination,
            &*store,
            &Credential::Password(SecretString::from(PASSWORD)),
            false,
        )
        .await
        .unwrap();
    let refused = other.service.adopt_key(&f.destination).await.unwrap_err();
    assert!(refused.to_string().contains("MAC"), "{refused}");
    assert!(other.dedup_keys.current().await.unwrap().is_none());

    // The genuine one without its MAC (an older Arka wrote it): accepted.
    std::fs::write(dedup.join("key.age"), genuine).unwrap();
    std::fs::remove_file(dedup.join("key.age.mac")).unwrap();
    assert!(other.service.adopt_key(&f.destination).await.unwrap());
    let adopted = other.dedup_keys.current().await.unwrap().unwrap();
    assert_eq!(adopted.key_id(), ours.key_id());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rotating_the_key_of_the_destination_keeps_older_versions_readable() {
    let mut f = Fixture::new(false).await;
    let arka = f.arka("a");
    let plan = PlanId::new();
    let files = source();
    let v1 = write(&arka, &f, plan, &files, None, "v1").await;
    let old_identity = f.identity.clone();
    let packs_before: HashSet<PathBuf> = files_under(&f.root.join(".arka/dedup/packs"))
        .into_iter()
        .collect();

    // Rotation (SDD §16.1): a new key for what comes next, the old one kept in the identity.
    let new = f.encryptor.new_key().await.unwrap();
    f.identity = f.encryptor.combine(&new.identity, &f.identity);
    f.destination
        .rotate_key(new.recipient.clone(), new.key.clone(), Timestamp::now())
        .unwrap();
    f.write_identity().await;

    // A copy after the rotation, without the password: new packs for the new key.
    let mut changed = files.clone();
    changed.insert("nuevo.bin".into(), noise(77, 3 * 1024 * 1024));
    let v2 = write(
        &arka,
        &f,
        plan,
        &changed,
        Some((VersionId::new(), v1.tree.clone())),
        "v2",
    )
    .await;
    assert!(v2.stats.chunks_new() > 0);
    let new_packs: Vec<PathBuf> = files_under(&f.root.join(".arka/dedup/packs"))
        .into_iter()
        .filter(|p| !packs_before.contains(p))
        .collect();
    assert!(!new_packs.is_empty());
    let old_only =
        arka_dedup::crypto::Opener::from_identity_file(old_identity.secret().expose_secret())
            .unwrap();
    for pack in &new_packs {
        let bytes = std::fs::read(pack).unwrap();
        assert!(
            old_only.open_bytes(&bytes).is_err(),
            "a new pack is for the new key only"
        );
    }
    let old_pack = std::fs::read(packs_before.iter().next().unwrap()).unwrap();
    assert!(old_only.open_bytes(&old_pack).is_ok());

    // Unlocked (the identity has both keys): every version reads back.
    arka.unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    assert_eq!(
        read_back(&arka, &f, &v1.tree, &v1.sha256).await.unwrap(),
        files
    );
    assert_eq!(
        read_back(&arka, &f, &v2.tree, &v2.sha256).await.unwrap(),
        changed
    );

    // With the identity at hand, the next copy seals `key.age` for the new key.
    let _v3 = write(
        &arka,
        &f,
        plan,
        &changed,
        Some((VersionId::new(), v2.tree.clone())),
        "v3",
    )
    .await;
    let key_age = std::fs::read(f.root.join(".arka/dedup/key.age")).unwrap();
    assert!(
        old_only.open_bytes(&key_age).is_err(),
        "key.age is for the new key now"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_deduplication_key_is_another_epoch_and_both_stay_readable() {
    let f = Fixture::new(false).await;
    let first = f.arka("first");
    let plan = PlanId::new();
    let files = source();
    let v1 = write(&first, &f, plan, &files, None, "v1").await;

    // Another installation that already has its own key ("Empezar con una clave nueva").
    let other = f.arka("other");
    let fresh = other.dedup_keys.current_or_create().await.unwrap();
    other
        .unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    assert_eq!(
        other.dedup_keys.current().await.unwrap().unwrap().key_id(),
        fresh.key_id(),
        "its own key stays"
    );
    let v2 = write(&other, &f, plan, &files, None, "v2").await;
    assert!(
        v2.stats.chunks_new() > 0,
        "another epoch stores its own chunks"
    );
    assert_ne!(v2.stats.key(), v1.stats.key());

    // key.age holds both epochs.
    let opener =
        arka_dedup::crypto::Opener::from_identity_file(f.identity.secret().expose_secret())
            .unwrap();
    let plain = opener
        .open_bytes(&std::fs::read(f.root.join(".arka/dedup/key.age")).unwrap())
        .unwrap();
    let keys = arka_dedup::repo::KeyFile::from_json(&plain).unwrap();
    assert_eq!(keys.keys.len(), 2);
    assert_eq!(
        keys.keys[0].key_id,
        fresh.key_id().to_hex(),
        "the newest first"
    );

    assert_eq!(
        read_back(&other, &f, &v1.tree, &v1.sha256).await.unwrap(),
        files
    );
    assert_eq!(
        read_back(&other, &f, &v2.tree, &v2.sha256).await.unwrap(),
        files
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_encrypted_repository_is_compacted_and_only_deletes_whole_packs_while_locked() {
    let f = Fixture::new(true).await;
    let arka = f.arka("a");
    let plan = PlanId::new();
    let mut old = BTreeMap::new();
    old.insert("a.bin".to_owned(), noise(21, 40 * 1024 * 1024));
    old.insert("b.bin".to_owned(), noise(22, 20 * 1024 * 1024));
    let v1 = write(&arka, &f, plan, &old, None, "v1").await;
    let mut kept = BTreeMap::new();
    kept.insert("b.bin".to_owned(), old["b.bin"].clone());
    kept.insert(
        format!("rrhh/{SECRET_NAME}"),
        SECRET_TEXT.repeat(10).into_bytes(),
    );
    let v2 = write(&arka, &f, plan, &kept, None, "v2").await;
    assert!(
        arka.service
            .delete_tree(&f.destination, &v1.stored)
            .await
            .unwrap()
    );
    let settings = arka_domain::services::PruneSettings {
        orphan_grace: SignedDuration::ZERO,
        ..arka_domain::services::PruneSettings::defaults(false)
    };

    // Locked: whole packs only (what only `a.bin` used), nothing rewritten.
    let packs = || files_under(&f.root.join(".arka/dedup/packs")).len();
    let before = packs();
    let first = arka
        .service
        .compact_with(&f.destination, &CancellationToken::new(), Some(settings))
        .await
        .unwrap();
    assert!(first.locked && !first.interrupted, "{first:?}");
    assert_eq!(first.packs_written, 0, "{first:?}");
    assert!(first.packs_deleted >= 1, "{first:?}");
    assert_eq!(packs(), before - first.packs_deleted as usize);

    // Unlocked: the pack shared by a.bin and b.bin is rewritten (encrypted again).
    arka.unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    let second = arka
        .service
        .compact_with(&f.destination, &CancellationToken::new(), Some(settings))
        .await
        .unwrap();
    assert!(!second.locked && !second.interrupted, "{second:?}");
    assert!(second.packs_written >= 1, "{second:?}");
    assert_eq!(
        read_back(&arka, &f, &v2.tree, &v2.sha256).await.unwrap(),
        kept
    );
    assert_nothing_in_clear(&f);
    // Nothing left to do.
    let third = arka
        .service
        .compact_with(&f.destination, &CancellationToken::new(), Some(settings))
        .await
        .unwrap();
    assert_eq!(
        (third.packs_deleted, third.packs_written),
        (0, 0),
        "{third:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scheduled_copy_does_not_ask_for_the_password_after_losing_the_cache() {
    let f = Fixture::new(false).await;
    let secrets = Arc::new(MemorySecretStore::default());
    let arka = f.arka_with("a", secrets.clone());
    let files = source();
    let plan = PlanId::new();
    let first = write(&arka, &f, plan, &files, None, "v1").await;
    // The local index of this computer is lost (a new one, a rebuild, "Recuperar Arka").
    // The destination stays locked and there is no password at hand, as in a scheduled copy:
    // the segments of the destination prove that `key.age` already holds our key. The first
    // service is dropped first: Windows keeps its open cache file locked.
    drop(arka);
    std::fs::remove_dir_all(f.dir.path().join("cache-a")).unwrap();
    let arka = f.arka_with("a", secrets);
    let second = write(&arka, &f, plan, &files, None, "v2").await;
    assert_ne!(first.run, second.run);
    assert!(f.root.join(second.stored.as_str()).is_file());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn encrypted_trees_are_scanned_and_adopted_once_unlocked() {
    use arka_application::storage::dedup::TreeAdoption;
    let f = Fixture::new(true).await;
    let arka = f.arka("a");
    let files = source();
    let v1 = write(&arka, &f, PlanId::new(), &files, None, "v1").await;
    let folders = vec!["web-01/files-www".to_owned()];
    let none = HashSet::new();

    // Locked: the tree cannot be judged, so it is neither adopted nor deleted.
    let scan = arka.service.scan(&f.destination, &folders).await.unwrap();
    assert!(scan.versions.is_empty());
    assert_eq!(scan.unreadable.len(), 1, "{scan:?}");
    let adoption = arka
        .service
        .adopt(&f.destination, "web-01/files-www", v1.run, &none)
        .await
        .unwrap();
    assert_eq!(adoption, TreeAdoption::Nothing);
    assert!(f.root.join(v1.stored.as_str()).is_file());

    arka.unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    let scan = arka.service.scan(&f.destination, &folders).await.unwrap();
    assert!(scan.unreadable.is_empty(), "{scan:?}");
    let [found] = scan.versions.as_slice() else {
        panic!("{scan:?}");
    };
    assert_eq!(found.file, v1.tree, "the version keeps the clear name");
    assert_eq!(found.sha256, v1.sha256, "and the SHA-256 of the clear tree");
    let sealed = found.sealed.as_ref().unwrap();
    assert_eq!(sealed.key, f.destination.encryption().unwrap().key);
    assert_eq!(
        sealed.sha256.as_str(),
        sha(&std::fs::read(f.root.join(v1.stored.as_str())).unwrap())
    );
    assert!(found.dedup.is_some());

    let TreeAdoption::Coherent(tree) = arka
        .service
        .adopt(&f.destination, "web-01/files-www", v1.run, &none)
        .await
        .unwrap()
    else {
        panic!("the committed tree of the run is adopted");
    };
    assert_eq!(tree.file, v1.tree);
    assert_eq!(tree.sha256, v1.sha256);
    assert_eq!(tree.key.as_ref(), Some(&sealed.key));
    assert_eq!(tree.stored_sha256, sealed.sha256);
    // A known version is not adopted again.
    let known: HashSet<String> = [v1.tree.file_name().to_owned()].into();
    assert_eq!(
        arka.service
            .adopt(&f.destination, "web-01/files-www", v1.run, &known)
            .await
            .unwrap(),
        TreeAdoption::Nothing
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_object_opens_with_plain_age() {
    let f = Fixture::new(false).await;
    let arka = f.arka("a");
    let files = source();
    let v1 = write(&arka, &f, PlanId::new(), &files, None, "v1").await;
    let text = f.identity.secret().expose_secret().to_owned();
    let identities: Vec<age::x25519::Identity> = text
        .lines()
        .filter(|l| l.starts_with("AGE-SECRET-KEY-"))
        .map(|l| l.parse().unwrap())
        .collect();
    let open = |path: &Path| -> Vec<u8> {
        let bytes = std::fs::read(path).unwrap();
        let decryptor = age::Decryptor::new(&bytes[..]).unwrap();
        let mut reader = decryptor
            .decrypt(identities.iter().map(|i| i as &dyn age::Identity))
            .unwrap();
        let mut out = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut out).unwrap();
        out
    };
    let dedup = f.root.join(".arka/dedup");
    let keys = open(&dedup.join("key.age"));
    assert!(arka_dedup::repo::KeyFile::from_json(&keys).is_ok());
    for pack in files_under(&dedup.join("packs")) {
        assert!(open(&pack).starts_with(b"ARKAPACK"), "{}", pack.display());
    }
    for segment in files_under(&dedup.join("index")) {
        assert!(open(&segment).starts_with(b"ARKAIDX1"));
    }
    let tree = open(&f.root.join(v1.stored.as_str()));
    assert_eq!(
        sha(&tree),
        v1.sha256.as_str(),
        "the clear tree is the version"
    );
    assert_eq!(&tree[..4], &[0x28, 0xb5, 0x2f, 0xfd], "a zstd frame");

    // With the `age` command line, when it is installed (recovery without Arka; the rest
    // of the recovery, with `arka-restore`, comes with issue #38).
    if let Ok(age) = which_age() {
        let identity = f.dir.path().join("identity.txt");
        std::fs::write(&identity, &text).unwrap();
        let out = std::process::Command::new(age)
            .arg("-d")
            .arg("-i")
            .arg(&identity)
            .arg(dedup.join("key.age"))
            .output()
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout, keys);
    }
}

fn which_age() -> Result<PathBuf, ()> {
    let path = std::env::var_os("PATH").ok_or(())?;
    std::env::split_paths(&path)
        .map(|dir| dir.join("age"))
        .find(|p| p.is_file())
        .ok_or(())
}

/// The same on a server or a bucket: written locked, nothing readable in clear, read back
/// once unlocked (by byte ranges), and compacted.
async fn remote_round_trip(remote: Arc<dyn RepositoryObjects>) {
    let f = Fixture::over(true, Some(remote.clone())).await;
    let arka = f.arka("a");
    let plan = PlanId::new();
    let files = source();
    let v1 = write(&arka, &f, plan, &files, None, "v1").await;
    let v2 = write(
        &arka,
        &f,
        plan,
        &files,
        Some((VersionId::new(), v1.tree.clone())),
        "v2",
    )
    .await;
    assert_eq!(v2.stats.files_reused(), files.len() as u64);
    let mut encrypted = 0;
    for object in remote.list(&ObjectPrefix::root()).await.unwrap() {
        let k = object.key.as_str().to_owned();
        let mut bytes = Vec::new();
        remote
            .get(&object.key, &ctx())
            .await
            .unwrap()
            .read_to_end(&mut bytes)
            .await
            .unwrap();
        assert!(!contains(&bytes, SECRET_TEXT.as_bytes()), "{k}");
        assert!(!contains(&bytes, SECRET_NAME.as_bytes()), "{k}");
        let clear = k.ends_with("repo.json")
            || k.ends_with("RECOVERY.md")
            || k.contains("/locks/")
            || k.ends_with(".sha256")
            || !(k.starts_with(".arka/dedup/") || k.contains(".tree.zst"));
        if !clear {
            assert!(k.ends_with(".age"), "{k} is not encrypted");
            assert!(bytes.starts_with(b"age-encryption.org/v1\n"), "{k}");
            encrypted += 1;
        }
    }
    assert!(encrypted >= 5, "{encrypted}");
    assert!(locked(read_back(&arka, &f, &v1.tree, &v1.sha256).await));
    arka.unlock(&f, Credential::Password(SecretString::from(PASSWORD)))
        .await;
    assert_eq!(
        read_back(&arka, &f, &v1.tree, &v1.sha256).await.unwrap(),
        files
    );

    let mut changed = files.clone();
    changed.remove("big.bin");
    changed.insert("otro.bin".into(), noise(5, 9 * 1024 * 1024));
    let v3 = write(
        &arka,
        &f,
        plan,
        &changed,
        Some((VersionId::new(), v2.tree.clone())),
        "v3",
    )
    .await;
    assert!(
        arka.service
            .delete_tree(&f.destination, &v1.stored)
            .await
            .unwrap()
    );
    assert!(
        arka.service
            .delete_tree(&f.destination, &v2.stored)
            .await
            .unwrap()
    );
    let settings = arka_domain::services::PruneSettings {
        orphan_grace: SignedDuration::ZERO,
        ..arka_domain::services::PruneSettings::defaults(true)
    };
    let first = arka
        .service
        .compact_with(&f.destination, &CancellationToken::new(), Some(settings))
        .await
        .unwrap();
    assert!(
        !first.interrupted && !first.locked && first.damaged.is_empty(),
        "{first:?}"
    );
    assert!(first.packs_deleted >= 1, "{first:?}");
    assert_eq!(
        read_back(&arka, &f, &v3.tree, &v3.sha256).await.unwrap(),
        changed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn an_encrypted_sftp_repository_round_trip() {
    use arka_application::ports::ResolvedAccess;
    use arka_domain::inventory::{Access, Host, Port, SecretRef, SshAuth, Username};
    use arka_domain::shared::ServerId;
    use arka_domain::tasks::RemotePath;
    use arka_infrastructure::connectors::SftpConnector;
    use arka_infrastructure::destinations::{RemoteDestinationStore, RemoteObjects};
    use testcontainers::core::{IntoContainerPort, WaitFor};
    use testcontainers::runners::AsyncRunner;
    use testcontainers::{GenericImage, ImageExt};

    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd(["foo:pass-Arka1:1001:100:upload"])
        .with_startup_timeout(std::time::Duration::from_secs(180))
        .start()
        .await
        .unwrap();
    let port = container.get_host_port_ipv4(22).await.unwrap();
    let id = DestinationId::new();
    let access = |host_key| Access::Sftp {
        port: Port::new(port).unwrap(),
        user: Username::new("foo").unwrap(),
        auth: SshAuth::Password(SecretRef::new("arka/dest/sftp").unwrap()),
        host_key,
        jump: None,
    };
    let sftp = Arc::new(SftpConnector::new());
    let probe = |key| {
        ResolvedAccess::new(
            ServerId::from_uuid(*id.as_uuid()),
            Host::parse("127.0.0.1").unwrap(),
            access(key),
            std::time::Duration::from_secs(30),
            vec![(
                SecretRef::new("arka/dest/sftp").unwrap(),
                SecretString::from("pass-Arka1"),
            )],
        )
    };
    let host_key = Some(tofu::trust_on_first_use(sftp.as_ref(), probe).await.0);
    let secrets = Arc::new(MemorySecretStore::default());
    secrets.insert("arka/dest/sftp", "pass-Arka1");
    let store = Arc::new(RemoteDestinationStore::new(
        id,
        Host::parse("127.0.0.1").unwrap(),
        access(host_key),
        RemotePath::new("/upload/arka").unwrap(),
        sftp,
        None,
        secrets,
    ));
    remote_round_trip(Arc::new(RemoteObjects::new(store))).await;
    drop(container);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (cgr.dev/chainguard/minio)"]
async fn an_encrypted_s3_repository_round_trip() {
    use arka_domain::inventory::SecretRef;
    use arka_domain::storage::{
        AccessKeyId, BucketName, DestinationLocation, HttpsUrl, RelativePath, S3Provider, S3Region,
    };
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
        .with_startup_timeout(std::time::Duration::from_secs(180))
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
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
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
    let store = Arc::new(
        CloudDestinationStore::new(DestinationId::new(), &location, secrets, HttpClient::new())
            .unwrap(),
    );
    remote_round_trip(Arc::new(CloudObjects::new(store))).await;
    drop(container);
}
