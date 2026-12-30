//! The deduplicated repository of a destination (ADR-013 §3, §7) through [`DedupService`],
//! on a folder of this computer: writes, reuse of the previous tree, reads with every chunk
//! and file checked, a failure injected at every step of the commit (never a tree without
//! its packs), a cancelled write (nothing left behind), adoption and the scan of
//! `RebuildCatalog`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod tofu;

use arka_time::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_application::ports::{
    ArchiveEntryKind, IndexBackup, IndexFile, IndexFileKind, IndexFileStatus, IndexMeta,
    StoreError, TransferContext,
};
use arka_application::storage::dedup::{
    DedupOpenError, DedupRepositories, DedupWriteRequest, DedupWriter, TreeAdoption,
};
use arka_application::storage::objects::{
    LockOwner, ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
use arka_application::storage::ports::DestinationStores;
use arka_application::testing::MemorySecretStore;
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{DestinationId, PlanId, RunId, Sha256, VersionId};
use arka_domain::storage::{Destination, DestinationName};
use arka_infrastructure::dedup::{DedupService, DedupServiceDeps, KeychainDedupKeys};
use arka_infrastructure::destinations::{DestinationRegistry, ObjectLocks, StaticVolumeWatcher};
use arka_infrastructure::repository::{LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::scheduling::DestinationLocks;
use arka_infrastructure::system::SystemClock;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncReadExt};
use sha2::Digest;
use tokio_util::sync::CancellationToken;

/// Which put fails.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    Pack,
    Segment,
    Sidecar,
    Tree,
    /// The presence check: the packs are "not there" after their upload.
    Presence,
}

/// What happens at the n-th call to the objects (counted from 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    /// The call never returns (a stuck connection: the caller's future is abandoned).
    Stall(usize),
    /// The call panics.
    Panic(usize),
}

/// Objects that fail at one step, or stop at the n-th call.
struct Failing {
    inner: Arc<dyn RepositoryObjects>,
    step: Mutex<Option<Step>>,
    puts: AtomicUsize,
    stop: Mutex<Option<Stop>>,
    calls: AtomicUsize,
    /// Whether the armed stop was reached.
    stopped: std::sync::atomic::AtomicBool,
}

impl Failing {
    fn hits(&self, step: Step) -> bool {
        *self.step.lock().unwrap() == Some(step)
    }

    /// Counts the call and stops at the armed one.
    async fn gate(&self) {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let stop = *self.stop.lock().unwrap();
        match stop {
            Some(Stop::Stall(at)) if at == n => {
                self.stopped.store(true, Ordering::SeqCst);
                futures::future::pending::<()>().await;
            }
            Some(Stop::Panic(at)) if at == n => {
                self.stopped.store(true, Ordering::SeqCst);
                panic!("injected panic at call {n}");
            }
            _ => {}
        }
    }

    fn arm(&self, stop: Option<Stop>) {
        *self.stop.lock().unwrap() = stop;
        self.calls.store(0, Ordering::SeqCst);
        self.stopped.store(false, Ordering::SeqCst);
    }
}

fn step_of(key: &ObjectKey) -> Option<Step> {
    let k = key.as_str();
    if k.starts_with(".arka/dedup/packs/") {
        Some(Step::Pack)
    } else if k.starts_with(".arka/dedup/index/") {
        Some(Step::Segment)
    } else if k.ends_with(".tree.zst.sha256") {
        Some(Step::Sidecar)
    } else if k.ends_with(".tree.zst") {
        Some(Step::Tree)
    } else {
        None
    }
}

#[async_trait]
impl RepositoryObjects for Failing {
    async fn put(
        &self,
        key: &ObjectKey,
        file: &Path,
        ctx: &TransferContext,
    ) -> Result<StoredObject, StoreError> {
        self.gate().await;
        self.puts.fetch_add(1, Ordering::SeqCst);
        if step_of(key).is_some_and(|s| self.hits(s)) {
            return Err(StoreError::Io(format!("injected failure: {key}")));
        }
        self.inner.put(key, file, ctx).await
    }
    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        self.gate().await;
        if step_of(key).is_some_and(|s| self.hits(s)) {
            return Err(StoreError::Io(format!("injected failure: {key}")));
        }
        self.inner.put_bytes(key, bytes).await
    }
    async fn get(
        &self,
        key: &ObjectKey,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.gate().await;
        self.inner.get(key, ctx).await
    }
    async fn get_range(
        &self,
        key: &ObjectKey,
        offset: u64,
        len: u64,
        ctx: &TransferContext,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, StoreError> {
        self.gate().await;
        self.inner.get_range(key, offset, len, ctx).await
    }
    async fn stat(&self, key: &ObjectKey) -> Result<Option<StoredObject>, StoreError> {
        self.gate().await;
        if self.hits(Step::Presence) && step_of(key) == Some(Step::Pack) {
            return Ok(None);
        }
        self.inner.stat(key).await
    }
    async fn list(&self, prefix: &ObjectPrefix) -> Result<Vec<StoredObject>, StoreError> {
        self.gate().await;
        self.inner.list(prefix).await
    }
    async fn delete(&self, key: &ObjectKey) -> Result<(), StoreError> {
        self.gate().await;
        self.inner.delete(key).await
    }
    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        self.gate().await;
        self.inner.remove_orphans().await
    }
    // No `local_path`: everything is read through `get_range`, as from a remote destination.
}

/// The registry, with the objects of *Este Mac* wrapped in [`Failing`].
struct Stores {
    registry: Arc<DestinationRegistry>,
    failing: Arc<Failing>,
}

#[async_trait]
impl DestinationStores for Stores {
    async fn store(
        &self,
        destination: &Destination,
    ) -> Result<Arc<dyn arka_application::ports::DestinationStore>, StoreError> {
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
        _destination: &Destination,
    ) -> Result<Arc<dyn RepositoryObjects>, StoreError> {
        Ok(self.failing.clone())
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    failing: Arc<Failing>,
    service: DedupService,
    destination: Destination,
    locks: Arc<DestinationLocks>,
    secrets: Arc<MemorySecretStore>,
}

fn fixture() -> Fixture {
    fixture_over(None)
}

/// A fixture whose repository lives in `remote` (a server or a bucket) instead of a folder.
fn fixture_over(remote: Option<Arc<dyn RepositoryObjects>>) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ArkaBackups");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&root).with_staging(dir.path().join("staging")),
    ));
    let secrets = Arc::new(MemorySecretStore::default());
    let registry = Arc::new(DestinationRegistry::new(
        Arc::new(VolumeDestination::new(storage)),
        Arc::new(StaticVolumeWatcher::new()),
        secrets.clone(),
    ));
    let destination =
        Destination::this_mac(DestinationName::new("Este Mac").unwrap(), Timestamp::now());
    let inner = match remote {
        Some(remote) => remote,
        None => futures::executor::block_on(registry.objects(&destination)).unwrap(),
    };
    let failing = Arc::new(Failing {
        inner,
        step: Mutex::new(None),
        puts: AtomicUsize::new(0),
        stop: Mutex::new(None),
        calls: AtomicUsize::new(0),
        stopped: std::sync::atomic::AtomicBool::new(false),
    });
    let locks = Arc::new(DestinationLocks::default());
    let service = DedupService::new(DedupServiceDeps {
        stores: Arc::new(Stores {
            registry,
            failing: failing.clone(),
        }),
        destination_locks: locks.clone(),
        repository_locks: Arc::new(ObjectLocks),
        owner: LockOwner {
            install_id: "test-install".into(),
            host: "Mac de pruebas".into(),
        },
        cache_root: dir.path().join("dedup"),
        destination_keys: None,
        keys: Arc::new(KeychainDedupKeys::new(secrets.clone())),
        clock: Arc::new(SystemClock),
    });
    Fixture {
        dir,
        root,
        failing,
        service,
        destination,
        locks,
        secrets,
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

fn row(path: &str, size: u64) -> IndexFile {
    let mut row = IndexFile::new(path, IndexFileKind::File, IndexFileStatus::Stored);
    row.size = size;
    row.mtime = Some(Timestamp::now() - SignedDuration::from_hours(1));
    row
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

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

/// The source of a test: path → bytes.
type Files = BTreeMap<String, Vec<u8>>;

fn source() -> Files {
    let mut files = BTreeMap::new();
    files.insert("big.bin".to_owned(), noise(3, 40 * 1024 * 1024));
    files.insert("a.txt".to_owned(), b"hola".to_vec());
    files.insert("dir/b.bin".to_owned(), noise(9, 700_000));
    files.insert("dir/empty".to_owned(), Vec::new());
    files
}

async fn begin(
    f: &Fixture,
    previous: Option<(VersionId, RepositoryPath)>,
) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
    begin_with(&f.service, f, previous).await
}

async fn begin_with(
    service: &DedupService,
    f: &Fixture,
    previous: Option<(VersionId, RepositoryPath)>,
) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
    let run = RunId::new();
    service
        .begin_write(
            &f.destination,
            DedupWriteRequest {
                run,
                plan: PlanId::new(),
                previous,
                staging: f.dir.path().join("staging").join(run.to_string()),
                cancel: CancellationToken::new(),
            },
        )
        .await
}

/// Writes `files` (reusing what `reuse` names); returns the tree and its SHA-256.
async fn write(
    f: &Fixture,
    files: &Files,
    previous: Option<(VersionId, RepositoryPath)>,
    reuse: &HashSet<&str>,
    name: &str,
) -> Result<(RepositoryPath, Sha256, arka_domain::catalog::DedupStats), StoreError> {
    write_with(&f.service, f, files, previous, reuse, name).await
}

async fn write_with(
    service: &DedupService,
    f: &Fixture,
    files: &Files,
    previous: Option<(VersionId, RepositoryPath)>,
    reuse: &HashSet<&str>,
    name: &str,
) -> Result<(RepositoryPath, Sha256, arka_domain::catalog::DedupStats), StoreError> {
    let mut writer = begin_with(service, f, previous).await.unwrap();
    let cleanup = writer.cleanup();
    let result = async {
        writer
            .add_entry(IndexFile::new(
                "dir",
                IndexFileKind::Dir,
                IndexFileStatus::Stored,
            ))
            .await?;
        for (path, bytes) in files {
            let r = row(path, bytes.len() as u64);
            if reuse.contains(path.as_str()) {
                assert!(
                    writer.previous(path).is_some(),
                    "{path} in the previous tree"
                );
                writer.reuse(r, None).await?;
            } else {
                let data: Box<dyn AsyncRead + Unpin + Send> =
                    Box::new(futures::io::Cursor::new(bytes.clone()));
                let added = writer
                    .add_file(r, None, data, &ctx())
                    .await
                    .map_err(|e| StoreError::Io(e.to_string()))?;
                assert_eq!(added.sha256, sha(bytes));
            }
        }
        writer.finish_packs(&ctx()).await?;
        writer.verify().await?;
        let target = RepositoryPath::new(format!("web-01/files-www/{name}.tree.zst")).unwrap();
        let committed = writer.commit(meta(RunId::new()), &target, &ctx()).await?;
        Ok((target, committed.sha256, committed.stats))
    }
    .await;
    if result.is_err() {
        cleanup.cleanup().await;
    }
    result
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

async fn read_all(f: &Fixture, tree: &RepositoryPath, sha256: &Sha256) -> Files {
    let entries = f
        .service
        .open_version(&f.destination, tree, sha256, &ctx())
        .await
        .unwrap();
    let mut out = BTreeMap::new();
    for (i, e) in entries.entries().iter().enumerate() {
        if e.kind != ArchiveEntryKind::File {
            continue;
        }
        let mut reader = entries.read(i).await.unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        out.insert(e.path.strip_prefix("files/").unwrap().to_owned(), bytes);
    }
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn writes_reuses_and_reads_back_every_byte() {
    let f = fixture();
    let files = source();
    let (tree1, sha1, stats1) = write(&f, &files, None, &HashSet::new(), "v1")
        .await
        .unwrap();
    assert_eq!(stats1.files_read(), 4);
    assert!(stats1.chunks_new() >= 30, "{stats1:?}");
    let packs = files_under(&f.root.join(".arka/dedup/packs"));
    assert!(
        packs.len() >= 2,
        "40 MiB of noise make more than one pack: {packs:?}"
    );
    assert_eq!(files_under(&f.root.join(".arka/dedup/index")).len(), 1);
    assert!(f.root.join(tree1.as_str()).is_file());
    assert!(f.root.join(format!("{tree1}.sha256")).is_file());
    assert_eq!(read_all(&f, &tree1, &sha1).await, files);
    assert!(
        !f.locks.is_busy(f.destination.id()),
        "the destination is free again"
    );

    // The same files again: reused (nothing read), no new pack, no new segment.
    let version = VersionId::new();
    let reuse: HashSet<&str> = files.keys().map(String::as_str).collect();
    let (tree2, sha2, stats2) = write(&f, &files, Some((version, tree1.clone())), &reuse, "v2")
        .await
        .unwrap();
    assert_eq!((stats2.files_read(), stats2.files_reused()), (0, 4));
    assert_eq!(stats2.chunks_new(), 0);
    assert_eq!(stats2.parent(), Some(version));
    assert_eq!(files_under(&f.root.join(".arka/dedup/packs")), packs);
    assert_eq!(read_all(&f, &tree2, &sha2).await, files);

    // One byte changed in the middle of the big file: one or two new chunks.
    let mut changed = files.clone();
    changed.get_mut("big.bin").unwrap()[20 * 1024 * 1024] ^= 0xff;
    let reuse: HashSet<&str> = ["a.txt", "dir/b.bin", "dir/empty"].into();
    let (tree3, sha3, stats3) = write(&f, &changed, Some((version, tree2)), &reuse, "v3")
        .await
        .unwrap();
    assert_eq!(stats3.files_read(), 1);
    assert!((1..=2).contains(&stats3.chunks_new()), "{stats3:?}");
    assert_eq!(read_all(&f, &tree3, &sha3).await, changed);
    // The first version is untouched.
    assert_eq!(read_all(&f, &tree1, &sha1).await, files);

    // A damaged tree is refused before anything is read.
    let wrong = Sha256::new(sha(b"x")).unwrap();
    assert!(
        f.service
            .open_version(&f.destination, &tree1, &wrong, &ctx())
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failure_at_any_step_never_leaves_a_tree_without_its_packs() {
    for step in [
        Step::Pack,
        Step::Segment,
        Step::Presence,
        Step::Sidecar,
        Step::Tree,
    ] {
        let f = fixture();
        let files = source();
        *f.failing.step.lock().unwrap() = Some(step);
        let failed = write(&f, &files, None, &HashSet::new(), "v1").await;
        assert!(failed.is_err(), "{step:?} must fail the write");
        assert!(
            !f.root.join("web-01/files-www/v1.tree.zst").exists(),
            "{step:?}: no tree"
        );
        let segments = files_under(&f.root.join(".arka/dedup/index"));
        let packs = files_under(&f.root.join(".arka/dedup/packs"));
        if matches!(step, Step::Pack | Step::Segment) {
            // Before the segment: the packs of the write are deleted.
            assert!(segments.is_empty(), "{step:?}: {segments:?}");
            assert!(packs.is_empty(), "{step:?}: {packs:?}");
        }
        assert!(
            !f.locks.is_busy(f.destination.id()),
            "{step:?}: the locks are released"
        );
        assert!(
            files_under(&f.root.join(".arka/dedup/locks")).is_empty(),
            "{step:?}: the repository lock is released"
        );
        // The next write works and reads back.
        *f.failing.step.lock().unwrap() = None;
        let (tree, sha256, _) = write(&f, &files, None, &HashSet::new(), "v2")
            .await
            .unwrap();
        assert_eq!(read_all(&f, &tree, &sha256).await, files, "{step:?}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_write_never_deletes_a_pack_that_already_existed() {
    let f = fixture();
    let files = source();
    // A first version leaves its packs in the destination.
    write(&f, &files, None, &HashSet::new(), "v1")
        .await
        .unwrap();
    let packs = files_under(&f.root.join(".arka/dedup/packs"));
    assert!(!packs.is_empty(), "{packs:?}");

    // A local index that does not know them (rebuilt, another computer, a partial
    // listing): the write re-chunks the same files and re-uploads the same pack ids.
    for segment in files_under(&f.root.join(".arka/dedup/index")) {
        std::fs::remove_file(segment).unwrap();
    }
    let registry = Arc::new(DestinationRegistry::new(
        Arc::new(VolumeDestination::new(Arc::new(LocalStorage::new(
            StoreConfig::new(&f.root).with_staging(f.dir.path().join("staging-fresh")),
        )))),
        Arc::new(StaticVolumeWatcher::new()),
        Arc::new(MemorySecretStore::default()),
    ));
    let other = DedupService::new(DedupServiceDeps {
        stores: Arc::new(Stores {
            registry,
            failing: f.failing.clone(),
        }),
        destination_locks: Arc::new(DestinationLocks::default()),
        repository_locks: Arc::new(ObjectLocks),
        owner: LockOwner {
            install_id: "test-install".into(),
            host: "Mac de pruebas".into(),
        },
        cache_root: f.dir.path().join("dedup-fresh"),
        destination_keys: None,
        keys: Arc::new(KeychainDedupKeys::new(f.secrets.clone())),
        clock: Arc::new(SystemClock),
    });

    // It fails before its segment: the packs were not created by this write.
    *f.failing.step.lock().unwrap() = Some(Step::Segment);
    let failed = write_with(&other, &f, &files, None, &HashSet::new(), "v2").await;
    assert!(failed.is_err(), "{:?}", failed.err());
    assert_eq!(
        files_under(&f.root.join(".arka/dedup/packs")),
        packs,
        "the packs of the first version stay"
    );

    // The repository is still usable.
    *f.failing.step.lock().unwrap() = None;
    let (tree, sha256, _) = write_with(&other, &f, &files, None, &HashSet::new(), "v3")
        .await
        .unwrap();
    assert_eq!(read_all(&f, &tree, &sha256).await, files);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_cancelled_write_leaves_nothing_behind() {
    let f = fixture();
    let mut writer = begin(&f, None).await.unwrap();
    let cleanup = writer.cleanup();
    let cancel = CancellationToken::new();
    let ctx = TransferContext::detached(cancel.clone());
    // A first file fills more than one pack; the second is cancelled in the middle.
    let big = noise(5, 70 * 1024 * 1024);
    writer
        .add_file(
            row("big.bin", big.len() as u64),
            None,
            Box::new(futures::io::Cursor::new(big)),
            &ctx,
        )
        .await
        .unwrap();
    cancel.cancel();
    let more = noise(6, 4 * 1024 * 1024);
    let err = writer
        .add_file(
            row("more.bin", more.len() as u64),
            None,
            Box::new(futures::io::Cursor::new(more)),
            &ctx,
        )
        .await;
    assert!(err.is_err());
    drop(writer);
    cleanup.cleanup().await;
    assert!(files_under(&f.root.join(".arka/dedup/packs")).is_empty());
    assert!(files_under(&f.root.join(".arka/dedup/index")).is_empty());
    assert!(files_under(&f.root.join(".arka/dedup/locks")).is_empty());
    assert!(!f.locks.is_busy(f.destination.id()));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_installation_cannot_write_at_the_same_time() {
    let f = fixture();
    let writer = begin(&f, None).await.unwrap();
    // Another installation, same folder.
    let other = DedupService::new(DedupServiceDeps {
        stores: Arc::new(Stores {
            registry: Arc::new(DestinationRegistry::new(
                Arc::new(VolumeDestination::new(Arc::new(LocalStorage::new(
                    StoreConfig::new(&f.root).with_staging(f.dir.path().join("staging2")),
                )))),
                Arc::new(StaticVolumeWatcher::new()),
                Arc::new(MemorySecretStore::default()),
            )),
            failing: f.failing.clone(),
        }),
        destination_locks: Arc::new(DestinationLocks::default()),
        repository_locks: Arc::new(ObjectLocks),
        owner: LockOwner {
            install_id: "other-install".into(),
            host: "Mac antiguo".into(),
        },
        cache_root: f.dir.path().join("dedup2"),
        destination_keys: None,
        keys: Arc::new(KeychainDedupKeys::new(Arc::new(
            MemorySecretStore::default(),
        ))),
        clock: Arc::new(SystemClock),
    });
    let run = RunId::new();
    let refused = other
        .begin_write(
            &f.destination,
            DedupWriteRequest {
                run,
                plan: PlanId::new(),
                previous: None,
                staging: f.dir.path().join("staging2").join(run.to_string()),
                cancel: CancellationToken::new(),
            },
        )
        .await;
    assert!(
        matches!(&refused, Err(DedupOpenError::InUse(host)) if host == "Mac de pruebas"),
        "{:?}",
        refused.err()
    );
    writer.cleanup().cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_previous_tree_keeps_the_nanoseconds_of_its_rows() {
    let f = fixture();
    let files = source();
    let version = VersionId::new();
    let (tree, _, _) = write(&f, &files, None, &HashSet::new(), "v1")
        .await
        .unwrap();
    // A local row re-written in the same second with the same size only differs in its
    // nanoseconds (and its inode/ctime): the tree keeps them.
    let writer = begin(&f, Some((version, tree))).await.unwrap();
    let previous = writer.previous("a.txt").unwrap();
    let mtime = previous.mtime.expect("the row has a modification time");
    assert_ne!(mtime.subsec_nanosecond(), 0, "{mtime}");
    writer.cleanup().cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn cancelling_a_read_stops_it() {
    let f = fixture();
    let files = source();
    let (tree, sha256, _) = write(&f, &files, None, &HashSet::new(), "v1")
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let ctx = TransferContext::detached(cancel.clone());
    let entries = f
        .service
        .open_version(&f.destination, &tree, &sha256, &ctx)
        .await
        .unwrap();
    let big = entries
        .entries()
        .iter()
        .position(|e| e.path.ends_with("big.bin"))
        .unwrap();
    let mut reader = entries.read(big).await.unwrap();
    // The operation is cancelled: the read stops at once instead of fetching every chunk of
    // the file (the token of the restore or the export reaches the reader).
    cancel.cancel();
    let mut buf = vec![0u8; 64 * 1024];
    assert!(
        AsyncReadExt::read(&mut reader, &mut buf).await.is_err(),
        "a cancelled read must fail"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trees_are_adopted_and_scanned() {
    let f = fixture();
    let files = source();
    let mut writer = begin(&f, None).await.unwrap();
    for (path, bytes) in &files {
        writer
            .add_file(
                row(path, bytes.len() as u64),
                None,
                Box::new(futures::io::Cursor::new(bytes.clone())),
                &ctx(),
            )
            .await
            .unwrap();
    }
    writer.finish_packs(&ctx()).await.unwrap();
    let run = RunId::new();
    let target = RepositoryPath::new("web-01/files-www/2026-11-26_031500.tree.zst").unwrap();
    let committed = writer.commit(meta(run), &target, &ctx()).await.unwrap();

    // Adoption: only a tree of this run that the registry does not know.
    let known: HashSet<String> = HashSet::new();
    let found = f
        .service
        .adopt(&f.destination, "web-01/files-www", RunId::new(), &known)
        .await
        .unwrap();
    assert_eq!(found, TreeAdoption::Nothing, "another run");
    match f
        .service
        .adopt(&f.destination, "web-01/files-www", run, &known)
        .await
        .unwrap()
    {
        TreeAdoption::Coherent(tree) => {
            assert_eq!(tree.file, target);
            assert_eq!(tree.sha256, committed.sha256);
            assert_eq!(tree.stats.files_read(), 4);
            assert_eq!(tree.files, 4);
        }
        other => panic!("{other:?}"),
    }

    // The scan of RebuildCatalog.
    let scan = f
        .service
        .scan(&f.destination, &["web-01/files-www".to_owned()])
        .await
        .unwrap();
    assert_eq!(scan.versions.len(), 1, "{:?}", scan.unreadable);
    let v = &scan.versions[0];
    assert_eq!(v.file, target);
    assert_eq!(v.sha256, committed.sha256);
    assert_eq!(v.run_id, Some(run));
    assert_eq!(v.dedup.unwrap().files_read(), 4);

    // A tree whose `.sha256` does not match is left in the destination, not deleted: its
    // packs stay referenced by a tree that a rebuild can still judge.
    std::fs::write(
        f.root.join(format!("{target}.sha256")),
        format!("{}  x\n", "0".repeat(64)),
    )
    .unwrap();
    let unconfirmed = f
        .service
        .adopt(&f.destination, "web-01/files-www", run, &known)
        .await
        .unwrap();
    assert!(
        matches!(unconfirmed, TreeAdoption::Unconfirmed { .. }),
        "{unconfirmed:?}"
    );
    assert!(f.root.join(target.as_str()).exists());

    // Nor is it adopted when its `.sha256` is missing (a partial copy of the repository).
    std::fs::remove_file(f.root.join(format!("{target}.sha256"))).unwrap();
    let missing = f
        .service
        .adopt(&f.destination, "web-01/files-www", run, &known)
        .await
        .unwrap();
    assert!(
        matches!(missing, TreeAdoption::Unconfirmed { .. }),
        "{missing:?}"
    );
    assert!(f.root.join(target.as_str()).exists());
}

// --- Docker: SFTP and S3 (MinIO) --------------------------------------------------------------

/// Objects listed under a prefix (a remote repository has no folder to look at).
async fn listed(f: &Fixture, prefix: &str) -> Vec<String> {
    f.failing
        .list(&ObjectPrefix::new(prefix).unwrap())
        .await
        .unwrap()
        .into_iter()
        .map(|o| o.key.as_str().to_owned())
        .collect()
}

/// Write, reuse, change, read back and a failed commit, over a remote repository.
async fn remote_round_trip(f: &Fixture) {
    let mut files = source();
    // Smaller than the local test: the uploads go through a container.
    files.insert("big.bin".to_owned(), noise(3, 12 * 1024 * 1024));
    let (tree1, sha1, stats1) = write(f, &files, None, &HashSet::new(), "v1").await.unwrap();
    assert_eq!(stats1.files_read(), 4);
    assert_eq!(read_all(f, &tree1, &sha1).await, files);
    let packs = listed(f, ".arka/dedup/packs").await;
    assert!(!packs.is_empty());

    let version = VersionId::new();
    let reuse: HashSet<&str> = files.keys().map(String::as_str).collect();
    let (tree2, sha2, stats2) = write(f, &files, Some((version, tree1.clone())), &reuse, "v2")
        .await
        .unwrap();
    assert_eq!((stats2.files_read(), stats2.chunks_new()), (0, 0));
    assert_eq!(listed(f, ".arka/dedup/packs").await, packs, "no new pack");
    assert_eq!(read_all(f, &tree2, &sha2).await, files);

    let mut changed = files.clone();
    changed.get_mut("big.bin").unwrap()[6 * 1024 * 1024] ^= 0xff;
    let reuse: HashSet<&str> = ["a.txt", "dir/b.bin", "dir/empty"].into();
    let (tree3, sha3, stats3) = write(f, &changed, Some((version, tree2.clone())), &reuse, "v3")
        .await
        .unwrap();
    assert!((1..=2).contains(&stats3.chunks_new()), "{stats3:?}");
    assert_eq!(read_all(f, &tree3, &sha3).await, changed);

    // A failed segment: the packs of that write are deleted, no tree, locks free.
    let before = listed(f, ".arka/dedup/packs").await;
    *f.failing.step.lock().unwrap() = Some(Step::Segment);
    let mut other = files.clone();
    other.insert("new.bin".to_owned(), noise(77, 3 * 1024 * 1024));
    assert!(write(f, &other, None, &HashSet::new(), "v4").await.is_err());
    *f.failing.step.lock().unwrap() = None;
    assert_eq!(listed(f, ".arka/dedup/packs").await, before);
    assert!(
        !listed(f, "web-01/files-www")
            .await
            .iter()
            .any(|k| k.contains("v4")),
        "no tree of the failed write"
    );
    assert!(listed(f, ".arka/dedup/locks").await.is_empty());

    // Retention and compaction (SDD §7.5, §10.16): the trees of v1 and v2 go; the
    // compaction lists the whole destination, frees the chunks only they used and v3 still
    // reads back; a second pass does nothing.
    assert!(f.service.delete_tree(&f.destination, &tree1).await.unwrap());
    assert!(f.service.delete_tree(&f.destination, &tree2).await.unwrap());
    let settings = arka_domain::services::PruneSettings {
        orphan_grace: SignedDuration::ZERO,
        ..arka_domain::services::PruneSettings::defaults(true)
    };
    let first = f
        .service
        .compact_with(&f.destination, &CancellationToken::new(), Some(settings))
        .await
        .unwrap();
    assert!(!first.interrupted && first.damaged.is_empty(), "{first:?}");
    assert_eq!(read_all(f, &tree3, &sha3).await, changed);
    let second = f
        .service
        .compact_with(&f.destination, &CancellationToken::new(), Some(settings))
        .await
        .unwrap();
    assert_eq!(
        (second.packs_deleted, second.packs_written),
        (0, 0),
        "{second:?}"
    );
    assert_eq!(read_all(f, &tree3, &sha3).await, changed);
    assert!(listed(f, ".arka/dedup/locks").await.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (atmoz/sftp)"]
async fn an_sftp_repository_writes_reuses_and_reads_back() {
    use arka_application::ports::ResolvedAccess;
    use arka_domain::inventory::{Access, Host, Port, SecretRef, SshAuth, Username};
    use arka_domain::shared::ServerId;
    use arka_domain::tasks::RemotePath;
    use arka_infrastructure::connectors::SftpConnector;
    use arka_infrastructure::destinations::{RemoteDestinationStore, RemoteObjects};
    use secrecy::SecretString;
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
    let f = fixture_over(Some(Arc::new(RemoteObjects::new(store))));
    remote_round_trip(&f).await;
    drop(container);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (cgr.dev/chainguard/minio)"]
async fn an_s3_repository_writes_reuses_and_reads_back() {
    use arka_domain::inventory::SecretRef;
    use arka_domain::storage::{
        AccessKeyId, BucketName, DestinationLocation, HttpsUrl, RelativePath, S3Provider, S3Region,
    };
    use arka_engines::cloud::http::{HttpClient, Origin};
    use arka_engines::cloud::s3::{S3Client, S3Config};
    use arka_infrastructure::destinations::{CloudDestinationStore, CloudObjects};
    use secrecy::SecretString;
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
    let f = fixture_over(Some(Arc::new(CloudObjects::new(store))));
    remote_round_trip(&f).await;
    drop(container);
}

/// Waits (2 s at most) until the destination and the repository lock are free.
async fn wait_free(f: &Fixture) -> bool {
    let lock_file = f.root.join(".arka/dedup/locks/test-install.json");
    for _ in 0..200 {
        if !f.locks.is_busy(f.destination.id()) && !lock_file.exists() {
            return true;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    false
}

/// A write abandoned (a cancelled run, `run_timeout`) or panicking at any call while it opens
/// the repository gives the destination and the repository lock back: the next write starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_abandoned_or_panicking_while_opening_releases_its_locks() {
    let f = Arc::new(fixture());
    // A first version, so the next writes also read the previous tree.
    let small: Files = [("a.txt".to_owned(), b"hola".to_vec())]
        .into_iter()
        .chain([("dir/b.bin".to_owned(), noise(9, 300_000))])
        .collect();
    let (tree, _, _) = write(&f, &small, None, &HashSet::new(), "v1")
        .await
        .unwrap();
    let previous = Some((VersionId::new(), tree));
    for panics in [false, true] {
        let mut at = 1;
        loop {
            let stop = if panics {
                Stop::Panic(at)
            } else {
                Stop::Stall(at)
            };
            f.failing.arm(Some(stop));
            let opening = {
                let (f, previous) = (f.clone(), previous.clone());
                tokio::spawn(async move {
                    let writer = begin(&f, previous).await;
                    if let Ok(writer) = &writer {
                        writer.cleanup().cleanup().await;
                    }
                    writer.is_ok()
                })
            };
            // Wait for the armed call to be reached (a slow CI runner can take a while to
            // get there) or for the future to finish by itself.
            let mut waited = 0u64;
            while !opening.is_finished() && waited < 10_000 {
                // A stall never returns: stop waiting once the call is reached. A panic
                // finishes the task, so wait for `is_finished` (the flag is set first).
                if !panics && f.failing.stopped.load(Ordering::SeqCst) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                waited += 10;
            }
            let reached = f.failing.stopped.load(Ordering::SeqCst);
            if !opening.is_finished() {
                // Dropped where it is, as `attempt_guarded` drops the attempt.
                opening.abort();
                let _ = opening.await;
                assert!(
                    reached && !panics,
                    "{stop:?}: stuck without reaching the stop"
                );
            } else {
                match opening.await {
                    Ok(opened) => {
                        assert!(!reached, "{stop:?}: reached but ended");
                        assert!(opened, "{stop:?}: the write opened");
                        break;
                    }
                    // The injected panic of the armed call.
                    Err(join) => assert!(join.is_panic() && reached, "{stop:?}: {join}"),
                }
            }
            f.failing.arm(None);
            assert!(
                wait_free(&f).await,
                "{stop:?}: the destination or the repository lock stayed taken"
            );
            // The next write starts (and ends).
            let next = tokio::time::timeout(std::time::Duration::from_secs(10), begin(&f, None))
                .await
                .unwrap_or_else(|_| panic!("{stop:?}: the next write waits forever"))
                .unwrap_or_else(|e| panic!("{stop:?}: {e}"));
            next.cleanup().cleanup().await;
            assert!(wait_free(&f).await, "{stop:?}: released after the cleanup");
            at += 1;
        }
        assert!(at > 3, "the opening makes several calls ({at})");
    }
}

/// Names that are ordinary on Linux and macOS (Maildir uses `:`): the version stays readable,
/// also from Windows.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn posix_names_with_colons_and_backslashes_read_back() {
    let f = fixture();
    let files: Files = [
        ("cur/1700000000.M1.mail:2,S".to_owned(), b"mail".to_vec()),
        (r"dir\a/b\c.txt".to_owned(), b"backslash".to_vec()),
        ("plain.txt".to_owned(), b"plain".to_vec()),
    ]
    .into();
    let written = write(&f, &files, None, &HashSet::new(), "v1")
        .await
        .unwrap();
    assert_eq!(read_all(&f, &written.0, &written.1).await, files);
}
