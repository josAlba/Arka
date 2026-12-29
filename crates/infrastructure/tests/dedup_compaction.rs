//! The retention and the compaction of a deduplicated repository (ADR-013 §5, SDD §7.5,
//! §10.16) through [`DedupService`], on a folder of this computer: deleting a version keeps
//! the others readable, the compaction frees the chunks nobody uses, a second pass does
//! nothing, the cap on rewrites defers what does not fit, a cancelled pass leaves everything
//! readable, a tree the cache never counted still protects its chunks, the shared space
//! counts every chunk once, and a property: with any sequence of writes, deletions,
//! compactions and failures injected at any write or delete of a compaction, every chunk of
//! every tree present can be read.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_time::{SignedDuration, Timestamp};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_application::ports::{
    ArchiveEntryKind, IndexBackup, IndexFile, IndexFileKind, IndexFileStatus, IndexMeta,
    StoreError, TransferContext,
};
use arka_application::storage::dedup::{DedupRepositories, DedupWriteRequest};
use arka_application::storage::objects::{
    LockOwner, ObjectKey, ObjectPrefix, RepositoryObjects, StoredObject,
};
use arka_application::storage::ports::DestinationStores;
use arka_application::testing::MemorySecretStore;
use arka_domain::catalog::RepositoryPath;
use arka_domain::services::{PruneSettings, SharedSpace};
use arka_domain::shared::{ByteSize, DestinationId, PlanId, RunId, Sha256, VersionId};
use arka_domain::storage::{Destination, DestinationName};
use arka_infrastructure::dedup::{DedupService, DedupServiceDeps, KeychainDedupKeys};
use arka_infrastructure::destinations::{DestinationRegistry, ObjectLocks, StaticVolumeWatcher};
use arka_infrastructure::repository::{LocalStorage, StoreConfig, VolumeDestination};
use arka_infrastructure::scheduling::DestinationLocks;
use arka_infrastructure::system::SystemClock;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncReadExt};
use proptest::prelude::*;
use tokio_util::sync::CancellationToken;

/// Objects that fail the `n`-th write or delete once armed (the injected cut).
struct Cutting {
    inner: Arc<dyn RepositoryObjects>,
    armed: Mutex<Option<usize>>,
    ops: AtomicUsize,
    /// Cancels this token at the first new pack written (a cancellation in the middle).
    cancel_on_pack: Mutex<Option<CancellationToken>>,
}

impl Cutting {
    fn op(&self, key: &ObjectKey) -> Result<(), StoreError> {
        let n = self.ops.fetch_add(1, Ordering::SeqCst);
        if *self.armed.lock().unwrap() == Some(n) {
            return Err(StoreError::Io(format!("injected cut at {key}")));
        }
        Ok(())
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
        self.op(key)?;
        let stored = self.inner.put(key, file, ctx).await?;
        if key.as_str().starts_with(".arka/dedup/packs/")
            && let Some(token) = self.cancel_on_pack.lock().unwrap().take()
        {
            token.cancel();
        }
        Ok(stored)
    }
    async fn put_bytes(&self, key: &ObjectKey, bytes: Vec<u8>) -> Result<StoredObject, StoreError> {
        self.op(key)?;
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
        self.op(key)?;
        self.inner.delete(key).await
    }
    async fn remove_orphans(&self) -> Result<u32, StoreError> {
        self.inner.remove_orphans().await
    }
    fn local_path(&self, key: &ObjectKey) -> Option<PathBuf> {
        self.inner.local_path(key)
    }
}

struct Stores {
    registry: Arc<DestinationRegistry>,
    objects: Arc<Cutting>,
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
        Ok(self.objects.clone())
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    root: PathBuf,
    objects: Arc<Cutting>,
    service: DedupService,
    destination: Destination,
    locks: Arc<DestinationLocks>,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ArkaBackups");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&root).with_staging(dir.path().join("staging")),
    ));
    let registry = Arc::new(DestinationRegistry::new(
        Arc::new(VolumeDestination::new(storage)),
        Arc::new(StaticVolumeWatcher::new()),
        Arc::new(MemorySecretStore::default()),
    ));
    let destination =
        Destination::this_mac(DestinationName::new("Este Mac").unwrap(), Timestamp::now());
    let inner = futures::executor::block_on(registry.objects(&destination)).unwrap();
    let objects = Arc::new(Cutting {
        inner,
        armed: Mutex::new(None),
        ops: AtomicUsize::new(0),
        cancel_on_pack: Mutex::new(None),
    });
    let locks = Arc::new(DestinationLocks::default());
    let service = DedupService::new(DedupServiceDeps {
        stores: Arc::new(Stores {
            registry,
            objects: objects.clone(),
        }),
        destination_locks: locks.clone(),
        repository_locks: Arc::new(ObjectLocks),
        owner: LockOwner {
            install_id: "test-install".into(),
            host: "Mac de pruebas".into(),
        },
        cache_root: dir.path().join("dedup"),
        destination_keys: None,
        keys: Arc::new(KeychainDedupKeys::new(Arc::new(
            MemorySecretStore::default(),
        ))),
        clock: Arc::new(SystemClock),
    });
    Fixture {
        dir,
        root,
        objects,
        service,
        destination,
        locks,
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

type Files = BTreeMap<String, Vec<u8>>;

/// Files of the seeds: `seed` → a file of 300–900 KB (shared seeds, shared chunks).
fn files(seeds: &[u64]) -> Files {
    seeds
        .iter()
        .map(|s| {
            let len = 300_000 + usize::try_from(s % 7).unwrap() * 100_000;
            (format!("f{s}.bin"), noise(*s, len))
        })
        .collect()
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

/// Writes a version of `files` named `name`; returns its tree and SHA-256.
async fn write(f: &Fixture, files: &Files, name: &str) -> (RepositoryPath, Sha256) {
    let run = RunId::new();
    let mut writer = f
        .service
        .begin_write(
            &f.destination,
            DedupWriteRequest {
                run,
                plan: PlanId::new(),
                previous: None,
                staging: f.dir.path().join("staging").join(run.to_string()),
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
    let target = RepositoryPath::new(format!("web-01/files-www/{name}.tree.zst")).unwrap();
    let committed = writer.commit(meta(run), &target, &ctx()).await.unwrap();
    (target, committed.sha256)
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

fn bytes_under(dir: &Path) -> u64 {
    files_under(dir)
        .iter()
        .map(|p| std::fs::metadata(p).unwrap().len())
        .sum()
}

/// Volume thresholds without the 24 h grace for leftovers (a test lives seconds).
fn settings() -> PruneSettings {
    PruneSettings {
        orphan_grace: SignedDuration::ZERO,
        ..PruneSettings::defaults(false)
    }
}

async fn compact(
    f: &Fixture,
    settings: PruneSettings,
) -> arka_application::storage::dedup::CompactionOutcome {
    f.service
        .compact_with(&f.destination, &CancellationToken::new(), Some(settings))
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deleting_and_compacting_frees_space_and_keeps_the_rest_readable() {
    let f = fixture();
    let a = files(&[1, 2, 3]);
    let b = files(&[2, 3, 4]);
    let c = files(&[5, 6]);
    let (ta, sa) = write(&f, &a, "v1").await;
    let (tb, sb) = write(&f, &b, "v2").await;
    let (tc, sc) = write(&f, &c, "v3").await;
    let packs = f.root.join(".arka/dedup/packs");
    let before = bytes_under(&packs);

    // The shared space: every chunk once; nothing is garbage yet.
    let known: HashMap<String, (VersionId, PlanId)> = [&ta, &tb, &tc]
        .iter()
        .map(|t| (t.as_str().to_owned(), (VersionId::new(), PlanId::new())))
        .collect();
    let space = f
        .service
        .space(&f.destination, &known)
        .await
        .unwrap()
        .unwrap();
    assert!(space.garbage().is_zero(), "{:?}", space.garbage());
    assert!(
        space.physical().bytes() >= before,
        "packs and trees counted"
    );

    // Deleting v1 and v3: their exclusive chunks become garbage; v2 still reads.
    assert!(f.service.delete_tree(&f.destination, &ta).await.unwrap());
    assert!(f.service.delete_tree(&f.destination, &tc).await.unwrap());
    assert!(!f.root.join(ta.as_str()).exists());
    assert!(!f.root.join(format!("{ta}.sha256")).exists());
    let space = f
        .service
        .space(&f.destination, &known)
        .await
        .unwrap()
        .unwrap();
    assert!(
        space.garbage().bytes() > 0,
        "the chunks of f1, f5 and f6 are garbage"
    );
    assert_eq!(read_all(&f, &tb, &sb).await, b);

    let first = compact(&f, settings()).await;
    assert!(first.packs_deleted > 0, "{first:?}");
    assert!(!first.interrupted);
    assert!(first.bytes_freed.bytes() > 0);
    assert!(first.damaged.is_empty());
    let after = bytes_under(&packs);
    assert!(after < before, "{after} < {before}");
    assert_eq!(read_all(&f, &tb, &sb).await, b);
    assert_eq!(
        files_under(&f.root.join(".arka/dedup/index")).len(),
        1,
        "one consolidated segment"
    );
    assert!(
        !f.locks.is_busy(f.destination.id()),
        "the destination is free"
    );
    assert!(
        files_under(&f.root.join(".arka/dedup/locks")).is_empty(),
        "lock released"
    );

    // Idempotent: the second pass does nothing.
    let second = compact(&f, settings()).await;
    assert_eq!(
        (second.packs_deleted, second.packs_written),
        (0, 0),
        "{second:?}"
    );
    assert_eq!(bytes_under(&packs), after);
    assert_eq!(read_all(&f, &tb, &sb).await, b);
    let _ = (sa, sc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cap_defers_rewrites_and_a_cancelled_pass_is_safe() {
    let f = fixture();
    let a = files(&[11, 12, 13, 14]);
    let b = files(&[21]);
    let (ta, _) = write(&f, &a, "v1").await;
    let (tb, sb) = write(&f, &b, "v2").await;
    // Keep half of v1 alive in another version.
    let keep = files(&[11, 12]);
    let (tk, sk) = write(&f, &keep, "v3").await;
    f.service.delete_tree(&f.destination, &ta).await.unwrap();

    // Nothing may be rewritten: the sparse packs are deferred, nothing is lost.
    let capped = compact(
        &f,
        PruneSettings {
            max_rewrite: Some(ByteSize::ZERO),
            ..settings()
        },
    )
    .await;
    assert_eq!(capped.packs_repacked, 0, "{capped:?}");
    assert_eq!(capped.bytes_rewritten, ByteSize::ZERO);
    assert!(capped.deferred_bytes.bytes() > 0, "{capped:?}");
    assert_eq!(read_all(&f, &tk, &sk).await, keep);
    assert_eq!(read_all(&f, &tb, &sb).await, b);

    // A pass cancelled when its first new pack is written: interrupted, everything reads,
    // and the next pass finishes the work.
    let cancel = CancellationToken::new();
    *f.objects.cancel_on_pack.lock().unwrap() = Some(cancel.clone());
    let cut = f
        .service
        .compact_with(&f.destination, &cancel, Some(settings()))
        .await
        .unwrap();
    assert!(cut.interrupted, "{cut:?}");
    assert_eq!(read_all(&f, &tk, &sk).await, keep);
    assert_eq!(read_all(&f, &tb, &sb).await, b);
    let done = compact(&f, settings()).await;
    assert!(!done.interrupted);
    assert!(done.packs_repacked > 0, "{done:?}");
    assert_eq!(read_all(&f, &tk, &sk).await, keep);
    assert_eq!(read_all(&f, &tb, &sb).await, b);
    assert_eq!(compact(&f, settings()).await.packs_deleted, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_tree_the_cache_never_counted_protects_its_chunks() {
    let f = fixture();
    let a = files(&[31, 32]);
    let (ta, sa) = write(&f, &a, "v1").await;
    // Another Arka with a fresh cache of its own (`dedup-other`): it never counted the
    // tree. The first cache stays where it is; it is still open (Windows cannot delete it).
    let g = Fixture {
        service: DedupService::new(DedupServiceDeps {
            stores: Arc::new(Stores {
                registry: Arc::new(DestinationRegistry::new(
                    Arc::new(VolumeDestination::new(Arc::new(LocalStorage::new(
                        StoreConfig::new(&f.root).with_staging(f.dir.path().join("staging")),
                    )))),
                    Arc::new(StaticVolumeWatcher::new()),
                    Arc::new(MemorySecretStore::default()),
                )),
                objects: f.objects.clone(),
            }),
            destination_locks: Arc::new(DestinationLocks::default()),
            repository_locks: Arc::new(ObjectLocks),
            owner: LockOwner {
                install_id: "other-install".into(),
                host: "Otro Mac".into(),
            },
            cache_root: f.dir.path().join("dedup-other"),
            destination_keys: None,
            keys: Arc::new(KeychainDedupKeys::new(Arc::new(
                MemorySecretStore::default(),
            ))),
            clock: Arc::new(SystemClock),
        }),
        ..f
    };
    let out = compact(&g, settings()).await;
    assert_eq!(out.packs_deleted, 0, "{out:?}");
    assert_eq!(read_all(&g, &ta, &sa).await, a);
}

#[derive(Debug, Clone)]
enum Op {
    /// A version of these seeds.
    Write(Vec<u64>),
    /// Deletes the n-th tree present (modulo).
    Delete(usize),
    /// A compaction, cut at its n-th write or delete (`None`: not cut).
    Compact(Option<usize>),
}

fn op() -> impl Strategy<Value = Op> {
    prop_oneof![
        prop::collection::vec(0u64..12, 1..4).prop_map(Op::Write),
        (0usize..8).prop_map(Op::Delete),
        prop::option::of(0usize..12).prop_map(Op::Compact),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, max_shrink_iters: 0, ..ProptestConfig::default() })]

    /// Whatever happens, every file of every tree present reads back exactly, and a last
    /// clean compaction followed by another one does nothing the second time.
    #[test]
    fn every_chunk_of_a_present_tree_stays_readable(ops in prop::collection::vec(op(), 1..10)) {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async move {
            let f = fixture();
            let mut present: Vec<(RepositoryPath, Sha256, Files)> = Vec::new();
            for (n, op) in ops.into_iter().enumerate() {
                match op {
                    Op::Write(seeds) => {
                        let fs = files(&seeds);
                        let (t, s) = write(&f, &fs, &format!("v{n:03}")).await;
                        present.push((t, s, fs));
                    }
                    Op::Delete(i) => {
                        if !present.is_empty() {
                            let (t, _, _) = present.remove(i % present.len());
                            f.service.delete_tree(&f.destination, &t).await.unwrap();
                        }
                    }
                    Op::Compact(cut) => {
                        let start = f.objects.ops.load(Ordering::SeqCst);
                        *f.objects.armed.lock().unwrap() = cut.map(|c| start + c);
                        let _ = f
                            .service
                            .compact_with(&f.destination, &CancellationToken::new(), Some(settings()))
                            .await;
                        *f.objects.armed.lock().unwrap() = None;
                    }
                }
                for (t, s, fs) in &present {
                    assert_eq!(&read_all(&f, t, s).await, fs, "after step {n}");
                }
            }
            compact(&f, settings()).await;
            let again = compact(&f, settings()).await;
            assert_eq!((again.packs_deleted, again.packs_written), (0, 0), "{again:?}");
            let seen: HashSet<&str> = present.iter().map(|(t, _, _)| t.as_str()).collect();
            for (t, s, fs) in &present {
                assert_eq!(&read_all(&f, t, s).await, fs);
            }
            assert_eq!(seen.len(), present.len());
        });
    }
}

/// A restore (any read of a version) fixes the packs of its chunks when it opens the version:
/// a compaction never runs under it — it is put off and the read ends with every file whole;
/// once the read is dropped, the compaction goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_compaction_never_rewrites_the_packs_a_read_is_using() {
    let f = fixture();
    let a = files(&[1, 2, 3]);
    let b = files(&[2, 3, 4]);
    let (ta, _) = write(&f, &a, "v1").await;
    let (tb, sb) = write(&f, &b, "v2").await;
    // v1 goes: the packs it shares with v2 must be rewritten to free its chunks.
    assert!(f.service.delete_tree(&f.destination, &ta).await.unwrap());
    let packs = f.root.join(".arka/dedup/packs");
    let before = files_under(&packs);

    // A restore opens v2 and reads its first file…
    let entries = f
        .service
        .open_version(&f.destination, &tb, &sb, &ctx())
        .await
        .unwrap();
    let files_of: Vec<usize> = entries
        .entries()
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == ArchiveEntryKind::File)
        .map(|(i, _)| i)
        .collect();
    let mut first = entries.read(files_of[0]).await.unwrap();
    let mut read = BTreeMap::new();
    let mut bytes = Vec::new();
    first.read_to_end(&mut bytes).await.unwrap();
    read.insert(files_of[0], bytes);
    // …and the retention of the safety backup launches the compaction meanwhile.
    let outcome = compact(&f, settings()).await;
    assert!(outcome.interrupted, "put off under a read: {outcome:?}");
    assert_eq!(outcome.packs_deleted, 0, "{outcome:?}");
    assert_eq!(files_under(&packs), before, "no pack touched");
    assert!(
        !f.locks.is_busy(f.destination.id()),
        "the destination is free"
    );
    // The restore ends: every file whole (each reader checks its SHA-256).
    for &i in &files_of[1..] {
        let mut reader = entries.read(i).await.unwrap();
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await.unwrap();
        read.insert(i, bytes);
    }
    let restored: Files = read
        .into_iter()
        .map(|(i, bytes)| {
            let path = &entries.entries()[i].path;
            (path.strip_prefix("files/").unwrap().to_owned(), bytes)
        })
        .collect();
    assert_eq!(restored, b);
    // A reader handed out keeps the packs too, even with the version dropped.
    let held_reader = entries.read(files_of[0]).await.unwrap();
    drop(entries);
    assert!(compact(&f, settings()).await.interrupted);
    drop(first);
    drop(held_reader);

    // Nothing reads any more: the compaction goes on and v2 still reads.
    let outcome = compact(&f, settings()).await;
    assert!(!outcome.interrupted, "{outcome:?}");
    assert!(outcome.packs_deleted > 0, "{outcome:?}");
    assert_eq!(read_all(&f, &tb, &sb).await, b);
}

/// Another Arka on the same destination deletes a version and compacts: its packs are gone,
/// and this one must not count on their chunks from its own cache.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_write_after_another_arka_compacted_stores_the_deleted_chunks_again() {
    let f = fixture();
    let (gone, kept) = (files(&[1]), files(&[2]));
    let (tree, _) = write(&f, &gone, "v1").await;
    write(&f, &kept, "v2").await;
    let other = Fixture {
        service: DedupService::new(DedupServiceDeps {
            stores: Arc::new(Stores {
                registry: Arc::new(DestinationRegistry::new(
                    Arc::new(VolumeDestination::new(Arc::new(LocalStorage::new(
                        StoreConfig::new(&f.root).with_staging(f.dir.path().join("staging-b")),
                    )))),
                    Arc::new(StaticVolumeWatcher::new()),
                    Arc::new(MemorySecretStore::default()),
                )),
                objects: f.objects.clone(),
            }),
            destination_locks: Arc::new(DestinationLocks::default()),
            repository_locks: Arc::new(ObjectLocks),
            owner: LockOwner {
                install_id: "another-install".into(),
                host: "Otro Mac".into(),
            },
            cache_root: f.dir.path().join("dedup-b"),
            destination_keys: None,
            keys: Arc::new(KeychainDedupKeys::new(Arc::new(
                MemorySecretStore::default(),
            ))),
            clock: Arc::new(SystemClock),
        }),
        dir: tempfile::tempdir().unwrap(),
        root: f.root.clone(),
        objects: f.objects.clone(),
        destination: f.destination.clone(),
        locks: Arc::new(DestinationLocks::default()),
    };
    assert!(
        other
            .service
            .delete_tree(&f.destination, &tree)
            .await
            .unwrap()
    );
    assert!(compact(&other, settings()).await.packs_deleted > 0);

    let (again, sha) = write(&f, &gone, "v3").await;
    assert_eq!(read_all(&f, &again, &sha).await, gone);
}
