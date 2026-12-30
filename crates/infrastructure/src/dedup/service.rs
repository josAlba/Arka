//! [`DedupService`]: the [`DedupRepositories`] of the app over the [`RepositoryObjects`] of
//! every destination family.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arka_application::ops::ports::{
    RepositoryScan, ScanOrigin, ScannedVersion, SealedScan, UnreadableFile,
};
use arka_application::ports::{
    ArchiveEntries, ArchiveError, Clock, IndexMeta, StoreError, TransferContext,
};
use arka_application::storage::crypto::DestinationKeys;
use arka_application::storage::dedup::{
    DedupOpenError, DedupRepositories, DedupWriteRequest, DedupWriter, FoundTree, TreeAdoption,
};
use arka_application::storage::objects::{
    LockOutcome, LockOwner, ObjectKey, ObjectPrefix, RepositoryLockKind, RepositoryLocks,
    RepositoryObjects,
};
use arka_application::storage::ports::DestinationStores;
use arka_dedup::cache::IndexCache;
use arka_dedup::repo::AGE_SUFFIX;
use arka_dedup::tree::{TreeDedup, TreeReader, parse_chunks};
use arka_domain::catalog::{ContentsSummary, DedupStats, DedupStatsParts, RepositoryPath};
use arka_domain::services::RepositorySpace;
use arka_domain::shared::{ByteSize, DedupKeyId, DestinationId, PlanId, RunId, Sha256, VersionId};
use arka_domain::storage::{Destination, KeyId};
use arka_domain::tasks::SourceKind;
use async_trait::async_trait;
use sha2::Digest;
use tokio_util::sync::CancellationToken;

use super::keys::KeychainDedupKeys;
use super::reader::DedupEntries;
use super::readers::{ReadLease, ReaderGates};
use super::repo::{
    Repo, RepoCrypto, Temp, Unlocker, blocking, check_format, dedup_error, initialise, key, lock,
    open_cache, read_all, read_config, sync_cache,
};
use super::writer::{DedupFileWriter, Held, PreviousRow, PreviousTree, WriterParts};
use crate::scheduling::DestinationLocks;
use crate::version_index::{close_index, file_counts, open_index, read_dedup, read_index_meta};

/// Why an encrypted tree of a locked destination is not described (`RebuildCatalog`).
const TREE_LOCKED: &str = "árbol cifrado: desbloquea el destino y vuelve a reconstruir el registro";

/// What [`DedupService`] is built from.
pub struct DedupServiceDeps {
    pub stores: Arc<dyn DestinationStores>,
    /// One writer per destination in this computer (shared with the synchronizer and the
    /// transfers).
    pub destination_locks: Arc<DestinationLocks>,
    /// The lock of each repository (other installations).
    pub repository_locks: Arc<dyn RepositoryLocks>,
    /// This installation.
    pub owner: LockOwner,
    /// `~/Library/Caches/Arka/dedup` (`%LOCALAPPDATA%\Arka\dedup`): the index caches.
    pub cache_root: PathBuf,
    pub keys: Arc<KeychainDedupKeys>,
    /// The identities unlocked in this session (reading a repository whose destination
    /// encrypts). `None`: encrypted repositories cannot be read (tests).
    pub destination_keys: Option<Arc<DestinationKeys>>,
    pub clock: Arc<dyn Clock>,
}

/// The index cache of a repository (`repo_id`, the cache).
type OpenCache = ([u8; 16], Arc<Mutex<IndexCache>>);

/// A destination's space and the fingerprint of the catalog it was computed with.
type CachedSpace = (u64, Option<RepositorySpace>);

/// The last shared space of each repository (`None`: no repository). A query does not list
/// the whole root every time: writes, deletions, transfers and compactions forget it.
#[derive(Clone, Default)]
pub(super) struct SpaceCache {
    /// Each destination's space, with the fingerprint of the trees the catalog knew when it
    /// was computed: a catalog that learns or forgets a version (a run's `Cataloging`,
    /// `RebuildCatalog`) gets a fresh one.
    entries: Arc<tokio::sync::Mutex<HashMap<DestinationId, CachedSpace>>>,
}

impl SpaceCache {
    /// A fingerprint of the trees the catalog knows (order-independent).
    pub(super) fn fingerprint_of<V: std::hash::Hash>(known: &HashMap<String, V>) -> u64 {
        use std::hash::{BuildHasher, Hash, Hasher};
        let state =
            std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default();
        known.iter().fold(known.len() as u64, |acc, (name, value)| {
            let mut h = state.build_hasher();
            name.hash(&mut h);
            value.hash(&mut h);
            acc ^ h.finish()
        })
    }

    pub(super) async fn get(
        &self,
        destination: DestinationId,
        fingerprint: u64,
    ) -> Option<Option<RepositorySpace>> {
        self.entries
            .lock()
            .await
            .get(&destination)
            .filter(|(f, _)| *f == fingerprint)
            .map(|(_, space)| space.clone())
    }

    pub(super) async fn put(
        &self,
        destination: DestinationId,
        fingerprint: u64,
        space: Option<RepositorySpace>,
    ) {
        self.entries
            .lock()
            .await
            .insert(destination, (fingerprint, space));
    }

    pub(super) async fn forget(&self, destination: DestinationId) {
        self.entries.lock().await.remove(&destination);
    }
}

/// See the module docs.
pub struct DedupService {
    pub(super) d: DedupServiceDeps,
    /// The index cache of each repository (one connection per repository in this process).
    caches: tokio::sync::Mutex<HashMap<DestinationId, OpenCache>>,
    /// The compaction running on each destination: a write that needs the destination
    /// cancels it (it gives the destination up and goes on later, SDD §10.16).
    pub(super) pruning: Mutex<HashMap<DestinationId, CancellationToken>>,
    /// The reads of each repository: the compaction never runs under them (SDD §10.16).
    pub(super) readers: Arc<ReaderGates>,
    /// `arka-restore` of this system, copied to the repositories of the volumes (SDD §16.4;
    /// `None`: not bundled with this build).
    restore_tool: Option<PathBuf>,
    /// The destinations whose `RECOVERY.md` and `arka-restore` were already checked in this
    /// process.
    recovery_checked: Mutex<HashSet<DestinationId>>,
    /// The last `RepositorySpace` of each destination (issue #56).
    pub(super) space_cache: SpaceCache,
}

/// The name of `arka-restore` of this system in `.arka/dedup/tools/` (format §1): `macos`
/// is the universal binary of the releases.
#[must_use]
pub fn restore_tool_name() -> String {
    let os = std::env::consts::OS;
    let arch = if os == "macos" {
        "universal"
    } else {
        std::env::consts::ARCH
    };
    format!("arka-restore-{os}-{arch}{}", std::env::consts::EXE_SUFFIX)
}

/// Whether two files have the same bytes (sizes first).
fn same_contents(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::metadata(a), std::fs::metadata(b)) else {
        return false;
    };
    if ma.len() != mb.len() {
        return false;
    }
    let hash = |p: &Path| -> Option<Vec<u8>> {
        use std::io::Read as _;
        let mut file = std::fs::File::open(p).ok()?;
        let mut hasher = sha2::Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = file.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            hasher.update(buf.get(..n)?);
        }
        Some(hasher.finalize().to_vec())
    };
    match (hash(a), hash(b)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

impl std::fmt::Debug for DedupService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DedupService")
            .field("cache_root", &self.d.cache_root)
            .finish_non_exhaustive()
    }
}

/// A tree read from its destination.
pub(super) struct LoadedTree {
    pub(super) plain: PathBuf,
    _guard: Temp,
    pub(super) plain_sha256: String,
    pub(super) stored_sha256: String,
    pub(super) stored_size: u64,
}

/// What a tree says about its version.
pub(super) struct TreeInfo {
    pub(super) meta: IndexMeta,
    pub(super) dedup: TreeDedup,
    pub(super) files: u64,
    pub(super) directories: u64,
    /// The distinct chunks it names.
    pub(super) chunks: HashSet<arka_dedup::ChunkId>,
}

fn to_u64(n: i64) -> u64 {
    u64::try_from(n).unwrap_or(0)
}

/// The statistics of a version from the `dedup` row of its tree (`tree_size`: the tree
/// itself is part of what the version added).
pub(crate) fn stats_of(d: &TreeDedup, tree_size: u64) -> Result<DedupStats, String> {
    let logical = to_u64(d.logical_bytes);
    let new_raw = to_u64(d.new_raw_bytes);
    DedupStats::new(DedupStatsParts {
        logical_bytes: ByteSize::new(logical),
        new_raw_bytes: ByteSize::new(new_raw),
        new_stored_bytes: ByteSize::new(to_u64(d.new_stored_bytes).saturating_add(tree_size)),
        reused_bytes: ByteSize::new(logical.saturating_sub(new_raw)),
        files_read: to_u64(d.files_read),
        files_reused: to_u64(d.files_reused),
        chunks_total: to_u64(d.chunks_total),
        chunks_new: to_u64(d.chunks_new),
        key: DedupKeyId::from_hex(&d.key_id).map_err(|e| e.to_string())?,
        parent: d.parent_version.as_deref().and_then(|v| v.parse().ok()),
    })
    .map_err(|e| e.to_string())
}

impl DedupService {
    #[must_use]
    pub fn new(deps: DedupServiceDeps) -> Self {
        Self {
            d: deps,
            caches: tokio::sync::Mutex::new(HashMap::new()),
            pruning: Mutex::new(HashMap::new()),
            readers: Arc::default(),
            restore_tool: None,
            recovery_checked: Mutex::new(HashSet::new()),
            space_cache: SpaceCache::default(),
        }
    }

    /// Registers a read of `destination` (see [`ReaderGates`]): a compaction running on it is
    /// asked to stop, and the read waits until it has.
    pub(super) async fn read_lease(&self, destination: DestinationId) -> ReadLease {
        self.readers
            .read(destination, || {
                if let Some(prune) = lock(&self.pruning).get(&destination) {
                    prune.cancel();
                }
            })
            .await
    }

    /// Copies `tool` (the `arka-restore` binary of this system) next to `RECOVERY.md` in
    /// the repositories of the volume destinations it writes to (SDD §16.4).
    #[must_use]
    pub fn with_restore_tool(mut self, tool: Option<PathBuf>) -> Self {
        self.restore_tool = tool.filter(|p| p.is_file());
        self
    }

    /// Brings what recovers the repository without Arka up to date, once per process and
    /// destination: `RECOVERY.md` (an older Arka wrote other text) and, in volume
    /// destinations, `arka-restore` in `.arka/dedup/tools/` when it is missing or another
    /// version. Never fails a write.
    async fn refresh_recovery_files(
        &self,
        destination: &Destination,
        objects: &dyn RepositoryObjects,
    ) {
        if !lock(&self.recovery_checked).insert(destination.id()) {
            return;
        }
        if let Ok(object) = key(arka_dedup::repo::RECOVERY_FILE) {
            let current = read_all(objects, &object).await.ok();
            if current.as_deref() != Some(super::repo::RECOVERY.as_bytes())
                && let Err(e) = objects
                    .put_bytes(&object, super::repo::RECOVERY.as_bytes().to_vec())
                    .await
            {
                tracing::warn!(destination = %destination.id(), error = %e, "RECOVERY.md not updated");
            }
        }
        let Some(tool) = self.restore_tool.clone() else {
            return;
        };
        let Ok(object) = key(&format!(
            "{}/tools/{}",
            arka_dedup::repo::DEDUP_DIR,
            restore_tool_name()
        )) else {
            return;
        };
        // Only volumes: a remote destination links the releases instead (cost and traffic).
        let Some(local) = objects.local_path(&object) else {
            return;
        };
        let (src, dst) = (tool.clone(), local.clone());
        if blocking(move || Ok(same_contents(&src, &dst)))
            .await
            .unwrap_or(false)
        {
            return;
        }
        let ctx = TransferContext::detached(CancellationToken::new());
        match objects.put(&object, &tool, &ctx).await {
            Ok(_) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ =
                        std::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o755));
                }
                tracing::info!(destination = %destination.id(), "arka-restore copied to the repository");
            }
            Err(e) => {
                tracing::warn!(destination = %destination.id(), error = %e, "arka-restore not copied");
            }
        }
    }

    pub(super) fn scratch_dir(&self, destination: DestinationId) -> PathBuf {
        self.d.cache_root.join(destination.to_string()).join("tmp")
    }

    /// Opens the repository of `destination` (`None`: it has none and `create` is false).
    pub(super) async fn open(
        &self,
        destination: &Destination,
        create: bool,
    ) -> Result<Option<Repo>, DedupOpenError> {
        let objects = self.d.stores.objects(destination).await?;
        let config = match read_config(&*objects).await? {
            Some(config) => config,
            None if create => {
                initialise(
                    &*objects,
                    self.d.clock.now(),
                    destination.encryption().is_some(),
                )
                .await?
            }
            None => return Ok(None),
        };
        check_format(&config).map_err(DedupOpenError::Format)?;
        if create {
            self.refresh_recovery_files(destination, &*objects).await;
        }
        let unlocker = self.d.destination_keys.as_ref().map(|keys| Unlocker {
            keys: keys.clone(),
            stores: self.d.stores.clone(),
            destination: destination.clone(),
        });
        let crypto = Arc::new(RepoCrypto::of(destination, config.encrypted, unlocker)?);
        let repo_id = config
            .repo_id_bytes()
            .map_err(|e| DedupOpenError::Format(e.to_string()))?;
        let cache = {
            let mut caches = self.caches.lock().await;
            match caches.get(&destination.id()) {
                Some((id, cache)) if *id == repo_id => cache.clone(),
                _ => {
                    // The cache of another repository in that folder is closed first: on
                    // Windows its files cannot be replaced while a connection holds them.
                    drop(caches.remove(&destination.id()));
                    let path = self
                        .d
                        .cache_root
                        .join(destination.id().to_string())
                        .join("index.sqlite");
                    let opened = blocking(move || open_cache(&path, repo_id)).await?;
                    let cache = Arc::new(Mutex::new(opened));
                    caches.insert(destination.id(), (repo_id, cache.clone()));
                    cache
                }
            }
        };
        let repo = Repo {
            objects,
            repo_id,
            cache,
            crypto,
        };
        sync_cache(&repo).await?;
        Ok(Some(repo))
    }

    /// The name a tree of `repo` has in the destination: `<version>.tree.zst`, with `.age`
    /// when the repository encrypts (either name is accepted).
    pub(super) fn stored_tree(repo: &Repo, tree: &RepositoryPath) -> RepositoryPath {
        if repo.crypto.encrypted {
            tree.unsealed().sealed()
        } else {
            tree.unsealed()
        }
    }

    /// Reads what a tree says (meta, `dedup` row, counts and chunks).
    pub(super) async fn describe(compressed: &Path, dir: &Path) -> Result<TreeInfo, String> {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        let db = dir.join(format!("{}.sqlite", uuid::Uuid::now_v7()));
        let _guard = Temp(db.clone());
        let (src, out) = (compressed.to_path_buf(), db.clone());
        let chunks = tokio::task::spawn_blocking(move || -> Result<HashSet<_>, String> {
            let file = std::fs::File::open(&src).map_err(|e| e.to_string())?;
            arka_dedup::tree::extract(std::io::BufReader::new(file), &out)
                .map_err(|e| e.to_string())?;
            let conn = rusqlite::Connection::open_with_flags(
                &out,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )
            .map_err(|e| e.to_string())?;
            let mut stmt = conn
                .prepare("SELECT chunks FROM files WHERE chunks IS NOT NULL")
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
            let mut chunks = HashSet::new();
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let blob: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
                chunks.extend(parse_chunks(&blob).map_err(|e| e.to_string())?);
            }
            Ok(chunks)
        })
        .await
        .map_err(|e| e.to_string())??;
        let mut conn = open_index(&db).await.map_err(|e| e.to_string())?;
        let meta = read_index_meta(&mut conn).await.map_err(|e| e.to_string());
        let dedup = read_dedup(&mut conn).await.map_err(|e| e.to_string());
        let (files, directories) = file_counts(&mut conn).await;
        close_index(conn).await;
        Ok(TreeInfo {
            meta: meta?,
            dedup: dedup?.ok_or_else(|| "el árbol no tiene la fila dedup".to_owned())?,
            files,
            directories,
            chunks,
        })
    }

    /// The folder of the last tree of `plan` in the local cache (ADR-013 §4): the clear
    /// tree of its last version, so the next copy detects changes without the password.
    pub(super) fn tree_cache_dir(&self, destination: DestinationId, plan: &str) -> PathBuf {
        self.d
            .cache_root
            .join(destination.to_string())
            .join("trees")
            .join(plan)
    }

    /// The file of a tree in the folder of its plan in the local cache.
    pub(super) fn tree_cache_file(dir: &Path, stored: &str) -> PathBuf {
        dir.join(stored.replace(['/', '\\', ':'], "_"))
    }

    /// Removes the tree `stored` from the local cache of the last trees (it was deleted).
    pub(super) async fn forget_cached_tree(&self, destination: DestinationId, stored: &str) {
        let root = self
            .d
            .cache_root
            .join(destination.to_string())
            .join("trees");
        let name = stored.replace(['/', '\\', ':'], "_");
        let _ = tokio::task::spawn_blocking(move || {
            for plan in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                let _ = std::fs::remove_file(plan.path().join(&name));
            }
        })
        .await;
    }

    /// The previous tree of a plan, for the change detection: from the local cache, or read
    /// from the destination. Encrypted and locked, there is none (every file is read; the
    /// chunks the index knows are not stored again).
    async fn previous(
        &self,
        repo: &Repo,
        destination: DestinationId,
        plan: PlanId,
        version: VersionId,
        tree: &RepositoryPath,
        staging: &Path,
    ) -> Result<Option<PreviousTree>, StoreError> {
        tokio::fs::create_dir_all(staging)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", staging.display())))?;
        let stored = Self::stored_tree(repo, tree);
        let cached = Self::tree_cache_file(
            &self.tree_cache_dir(destination, &plan.to_string()),
            stored.as_str(),
        );
        let object = key(stored.as_str())?;
        let (path, temp) = if tokio::fs::try_exists(&cached).await.unwrap_or(false) {
            (cached, None)
        } else {
            match repo
                .fetch_plain(&object, staging, &CancellationToken::new())
                .await
            {
                Ok(found) => found,
                Err(StoreError::NotFound(_)) => return Ok(None),
                Err(StoreError::Locked(_)) => {
                    tracing::info!(tree = %stored, "previous tree not read: its destination is locked; every file is read");
                    return Ok(None);
                }
                Err(e) => return Err(e),
            }
        };
        let scratch = staging.join("previous.sqlite");
        let cache = repo.cache.clone();
        let previous = blocking(move || {
            let _temp = temp;
            let file = std::fs::File::open(&path).map_err(|e| StoreError::Io(e.to_string()))?;
            let reader =
                TreeReader::open(std::io::BufReader::new(file), &scratch).map_err(dedup_error)?;
            let Some(dedup) = reader.dedup().map_err(dedup_error)? else {
                return Ok(None);
            };
            let Ok(key) = DedupKeyId::from_hex(&dedup.key_id) else {
                return Ok(None);
            };
            let cache = lock(&cache);
            let mut rows = HashMap::new();
            reader
                .for_each_file(|f| {
                    let Some(chunks) = f.chunks else {
                        return Ok(());
                    };
                    let mut lost = false;
                    for id in &chunks {
                        if !cache.contains(id)? {
                            lost = true;
                            break;
                        }
                    }
                    rows.insert(
                        f.path,
                        PreviousRow {
                            size: u64::try_from(f.size).unwrap_or(0),
                            mtime: f.mtime,
                            mtime_nsec: f.mtime_nsec,
                            ctime: f.ctime,
                            ctime_nsec: f.ctime_nsec,
                            inode: f.inode,
                            dev: f.dev,
                            stored: f.status == "stored",
                            sha256: f.sha256,
                            chunks: chunks.iter().flat_map(|c| c.0).collect(),
                            lost,
                        },
                    );
                    Ok(())
                })
                .map_err(dedup_error)?;
            Ok(Some(PreviousTree { version, key, rows }))
        })
        .await?;
        Ok(previous)
    }

    /// Whether every chunk of `chunks` can be read from the repository.
    async fn all_indexed(
        repo: &Repo,
        chunks: HashSet<arka_dedup::ChunkId>,
    ) -> Result<u64, StoreError> {
        let cache = repo.cache.clone();
        blocking(move || {
            let cache = lock(&cache);
            let mut missing = 0u64;
            for id in &chunks {
                if !cache.contains(id).map_err(dedup_error)? {
                    missing += 1;
                }
            }
            Ok(missing)
        })
        .await
    }

    /// The key of the destination an encrypted tree was sealed with (the current one: the
    /// identity holds every key, so any opens it). `None` for a tree in clear, or when the
    /// destination no longer encrypts.
    pub(super) fn copy_key(destination: &Destination, stored: &RepositoryPath) -> Option<KeyId> {
        stored
            .is_sealed()
            .then(|| destination.encryption().map(|e| e.key.clone()))
            .flatten()
    }

    /// A tree of the destination, as stored and decrypted: its clear file in `dir`, the
    /// SHA-256 of both and the size as stored. `Locked` when it is encrypted and the
    /// destination is locked. The stored tree streams to disk (never into memory) and the
    /// download stops with the operation.
    pub(super) async fn load_tree(
        repo: &Repo,
        object: &ObjectKey,
        dir: &Path,
        cancel: &CancellationToken,
    ) -> Result<LoadedTree, StoreError> {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", dir.display())))?;
        let id = uuid::Uuid::now_v7();
        let stored_path = dir.join(format!("{id}.tree.zst.stored"));
        let stored_guard = Temp(stored_path.clone());
        repo.download(object, &stored_path, cancel).await?;
        let stored_size = tokio::fs::metadata(&stored_path)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", stored_path.display())))?
            .len();
        let stored_sha256 = hash_file_at(&stored_path).await?;
        let plain = if object.as_str().ends_with(AGE_SUFFIX) {
            let opener = repo.crypto.opener().await?;
            let path = dir.join(format!("{id}.tree.zst"));
            let guard = Temp(path.clone());
            let (source, output) = (stored_path.clone(), path.clone());
            blocking(move || {
                opener
                    .open_file(&source, &output)
                    .map(|_| ())
                    .map_err(dedup_error)
            })
            .await?;
            drop(stored_guard);
            let _ = tokio::fs::remove_file(&stored_path).await;
            let plain_sha256 = hash_file_at(&path).await?;
            LoadedTree {
                plain: path,
                _guard: guard,
                plain_sha256,
                stored_sha256,
                stored_size,
            }
        } else {
            LoadedTree {
                plain: stored_path.clone(),
                _guard: stored_guard,
                plain_sha256: stored_sha256.clone(),
                stored_sha256,
                stored_size,
            }
        };
        Ok(plain)
    }

    /// The `.sha256` of a tree (`None` if it has none).
    pub(super) async fn sidecar(objects: &dyn RepositoryObjects, tree: &str) -> Option<String> {
        let object = key(&format!("{tree}.sha256")).ok()?;
        let bytes = read_all(objects, &object).await.ok()?;
        crate::ops::parse_sha256_sidecar(&String::from_utf8_lossy(&bytes))
    }
}

/// The SHA-256 (hex) of a file, in a blocking thread.
async fn hash_file_at(path: &Path) -> Result<String, StoreError> {
    let path = path.to_path_buf();
    blocking(move || {
        crate::ops::hash_file(&path).map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))
    })
    .await
}

fn to_open_error(e: DedupOpenError) -> StoreError {
    match e {
        DedupOpenError::Store(e) => e,
        other => StoreError::Unavailable(other.to_string()),
    }
}

#[async_trait]
impl DedupRepositories for DedupService {
    async fn begin_write(
        &self,
        destination: &Destination,
        request: DedupWriteRequest,
    ) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
        let id = destination.id();
        // A compaction of this destination gives it up (it goes on later).
        if let Some(prune) = lock(&self.pruning).get(&id) {
            prune.cancel();
        }
        // Armed as soon as the destination is taken: a cancelled run or a `run_timeout`
        // abandons this future anywhere below, and the drop gives everything back.
        let Some(lease) = self.d.destination_locks.lease(&[id], &request.cancel).await else {
            return Err(DedupOpenError::Cancelled);
        };
        self.open_for_write(destination, request, Held::new(Some(lease)))
            .await
    }

    async fn open_version(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
        sha256: &Sha256,
        ctx: &TransferContext,
    ) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
        let unavailable = |e: StoreError| ArchiveError::Io(e.to_string());
        // Registered before the locations of the chunks are read: until the version is
        // dropped, no compaction rewrites the packs it uses.
        let reading = self.read_lease(destination.id()).await;
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => {
                return Err(ArchiveError::Corrupt(format!(
                    "{} no tiene repositorio de copias incrementales",
                    destination.name()
                )));
            }
            Err(DedupOpenError::Store(StoreError::Locked(id))) => {
                return Err(ArchiveError::Locked(id));
            }
            Err(e) => return Err(unavailable(to_open_error(e))),
        };
        if ctx.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }
        let keys = self.epoch_keys(&repo).await;
        let tree = Self::stored_tree(&repo, tree);
        DedupEntries::open(
            repo,
            &tree,
            sha256,
            keys,
            &self.scratch_dir(destination.id()),
            reading,
            ctx.cancel.clone(),
        )
        .await
        .map(|e| Box::new(e) as Box<dyn ArchiveEntries>)
    }

    async fn adopt(
        &self,
        destination: &Destination,
        folder: &str,
        run: RunId,
        known: &HashSet<String>,
    ) -> Result<TreeAdoption, StoreError> {
        let Some(repo) = self.open(destination, false).await.map_err(to_open_error)? else {
            return Ok(TreeAdoption::Nothing);
        };
        let mut candidates: Vec<String> = repo
            .objects
            .list(&ObjectPrefix::new(folder)?)
            .await?
            .into_iter()
            .map(|o| o.key.as_str().to_owned())
            .filter(|k| {
                let name = k.rsplit('/').next().unwrap_or_default();
                let clear = name.strip_suffix(AGE_SUFFIX).unwrap_or(name);
                clear.ends_with(".tree.zst") && !known.contains(clear)
            })
            .collect();
        // Newest first (the names are timestamps).
        candidates.sort_unstable_by(|a, b| b.cmp(a));
        let dir = self.scratch_dir(destination.id());
        for candidate in candidates {
            let object = key(&candidate)?;
            let tree = match Self::load_tree(&repo, &object, &dir, &CancellationToken::new()).await
            {
                Ok(tree) => tree,
                // Encrypted and locked: it cannot be judged, so it is left alone.
                Err(StoreError::Locked(_)) => return Ok(TreeAdoption::Nothing),
                Err(e) => return Err(e),
            };
            let Ok(info) = Self::describe(&tree.plain, &dir).await else {
                continue;
            };
            if info.meta.backup.run_id != run.to_string() {
                continue;
            }
            let stored =
                RepositoryPath::new(&candidate).map_err(|e| StoreError::Io(e.to_string()))?;
            let file = stored.unsealed();
            let key_of_copy = Self::copy_key(destination, &stored);
            let reason = match Self::sidecar(&*repo.objects, &candidate).await {
                None => Some("falta su fichero .sha256".to_owned()),
                Some(expected) if expected != tree.stored_sha256 => {
                    Some("el SHA-256 no coincide con su fichero .sha256".to_owned())
                }
                Some(_) if stored.is_sealed() && key_of_copy.is_none() => {
                    Some("está cifrado y su destino ya no cifra".to_owned())
                }
                Some(_) => match Self::all_indexed(&repo, info.chunks.clone()).await? {
                    0 => None,
                    n => Some(format!("{n} fragmentos que nombra no están en el índice")),
                },
            };
            if let Some(reason) = reason {
                // Never deleted: the tree is in the destination, and the local cache can
                // be incomplete (a rebuilt one, another computer, a segment left out).
                // Deleting it would make its packs garbage for the next compaction.
                tracing::warn!(destination = %destination.id(), file = %file, reason, "uncataloged tree left unconfirmed");
                return Ok(TreeAdoption::Unconfirmed { file, reason });
            }
            let stats = stats_of(&info.dedup, tree.stored_size).map_err(StoreError::Io)?;
            let (cache, name, owner, chunks) = (
                repo.cache.clone(),
                candidate.clone(),
                info.meta.plan.id.clone(),
                info.chunks.clone(),
            );
            let _ = blocking(move || {
                lock(&cache)
                    .add_tree(&name, Some(&owner), chunks)
                    .map_err(dedup_error)
            })
            .await;
            let sha = |hex: &str| Sha256::new(hex).map_err(|e| StoreError::Io(e.to_string()));
            return Ok(TreeAdoption::Coherent(FoundTree {
                file,
                tree_size: ByteSize::new(tree.stored_size),
                sha256: sha(&tree.plain_sha256)?,
                stored_sha256: sha(&tree.stored_sha256)?,
                key: key_of_copy,
                stats,
                created_at: info.meta.backup.created_at,
                files: info.files,
                directories: info.directories,
                warnings: info.meta.backup.warnings,
            }));
        }
        Ok(TreeAdoption::Nothing)
    }

    async fn scan(
        &self,
        destination: &Destination,
        folders: &[String],
    ) -> Result<RepositoryScan, StoreError> {
        let mut out = RepositoryScan::default();
        let Some(repo) = self.open(destination, false).await.map_err(to_open_error)? else {
            return Ok(out);
        };
        let dir = self.scratch_dir(destination.id());
        // The references of every tree present (the cache of another computer, or one
        // rebuilt after "Recuperar Arka"): best effort, an encrypted tree needs the identity.
        match repo.objects.list(&ObjectPrefix::root()).await {
            Ok(all) => {
                let listing = super::prune::Listing::of(all);
                if let Err(e) = self.reconcile_trees(&repo, &listing.trees, &dir).await {
                    tracing::info!(destination = %destination.id(), error = %e, "trees not counted while scanning");
                }
            }
            Err(e) => {
                tracing::info!(destination = %destination.id(), error = %e, "trees not counted while scanning")
            }
        }
        let mut seen = HashSet::new();
        for folder in folders {
            let Ok(prefix) = ObjectPrefix::new(folder) else {
                continue;
            };
            for object in repo.objects.list(&prefix).await? {
                let name = object.key.file_name();
                let clear = name.strip_suffix(AGE_SUFFIX).unwrap_or(name);
                if !clear.ends_with(".tree.zst") || !seen.insert(object.key.clone()) {
                    continue;
                }
                let described: Result<ScannedVersion, String> = async {
                    let tree = Self::load_tree(&repo, &object.key, &dir, &CancellationToken::new())
                        .await
                        .map_err(|e| match e {
                            StoreError::Locked(_) => TREE_LOCKED.to_owned(),
                            other => other.to_string(),
                        })?;
                    let stored_sha = Self::sidecar(&*repo.objects, object.key.as_str())
                        .await
                        .unwrap_or_else(|| tree.stored_sha256.clone());
                    let info = Self::describe(&tree.plain, &dir).await?;
                    let stats = stats_of(&info.dedup, object.size.bytes())?;
                    let b = &info.meta.backup;
                    let stored =
                        RepositoryPath::new(object.key.as_str()).map_err(|e| e.to_string())?;
                    let sha = |hex: &str| Sha256::new(hex).map_err(|e| e.to_string());
                    let sealed = if stored.is_sealed() {
                        let key = Self::copy_key(destination, &stored).ok_or_else(|| {
                            "árbol cifrado en un destino que ya no cifra".to_owned()
                        })?;
                        Some(SealedScan {
                            key,
                            size: object.size,
                            sha256: sha(&stored_sha)?,
                        })
                    } else {
                        None
                    };
                    let version_sha = if sealed.is_some() {
                        tree.plain_sha256.clone()
                    } else {
                        stored_sha.clone()
                    };
                    Ok(ScannedVersion {
                        file: stored.unsealed(),
                        stored_size: object.size,
                        sha256: sha(&version_sha)?,
                        version_id: b.version_id.parse().ok(),
                        run_id: b.run_id.parse().ok(),
                        plan_id: info.meta.plan.id.parse().ok(),
                        plan_name: Some(info.meta.plan.name.clone()).filter(|n| !n.is_empty()),
                        server_id: info.meta.server.id.parse().ok(),
                        server_name: Some(info.meta.server.name.clone()).filter(|n| !n.is_empty()),
                        kind: SourceKind::Files,
                        created_at: b.created_at,
                        original_size: stats.logical_bytes(),
                        contents: ContentsSummary::Files {
                            files: info.files,
                            directories: info.directories,
                            breakdown: Vec::new(),
                        },
                        warnings: b.warnings,
                        origin: ScanOrigin::Index,
                        destination: (!destination.is_default()).then(|| destination.id()),
                        sealed,
                        dedup: Some(stats),
                    })
                }
                .await;
                match described {
                    Ok(version) => out.versions.push(version),
                    Err(reason) => out.unreadable.push(UnreadableFile {
                        locked: reason == TREE_LOCKED,
                        ..UnreadableFile::new(object.key.as_str(), reason)
                    }),
                }
            }
        }
        Ok(out)
    }

    async fn delete_tree(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
    ) -> Result<bool, StoreError> {
        self.delete_tree_impl(destination, tree).await
    }

    async fn adopt_key(&self, destination: &Destination) -> Result<bool, StoreError> {
        self.adopt_key_impl(destination).await
    }

    async fn space(
        &self,
        destination: &Destination,
        trees: &HashMap<String, (VersionId, arka_domain::shared::PlanId)>,
    ) -> Result<Option<arka_domain::services::RepositorySpace>, StoreError> {
        self.space_impl(destination, trees).await
    }

    async fn compaction_due(&self, destination: &Destination) -> Result<bool, StoreError> {
        self.compaction_due_impl(destination).await
    }

    async fn compact(
        &self,
        destination: &Destination,
        cancel: &CancellationToken,
    ) -> Result<arka_application::storage::dedup::CompactionOutcome, DedupOpenError> {
        let outcome = self.compact_impl(destination, cancel).await;
        self.space_cache.forget(destination.id()).await;
        outcome
    }

    async fn replicate(
        &self,
        from: &Destination,
        to: &Destination,
        request: arka_application::storage::dedup::ReplicateRequest,
        ctx: &TransferContext,
    ) -> Result<
        arka_application::storage::dedup::ReplicatedCopy,
        arka_application::storage::dedup::ReplicateError,
    > {
        let outcome = self.replicate_impl(from, to, request, ctx).await;
        self.space_cache.forget(to.id()).await;
        outcome
    }

    async fn check_packs(
        &self,
        destination: &Destination,
        sample: arka_application::storage::dedup::PackSample,
        ctx: &TransferContext,
    ) -> Result<Option<arka_application::storage::dedup::PackCheck>, StoreError> {
        let outcome = self.check_packs_impl(destination, sample, ctx).await;
        if let Ok(Some(check)) = &outcome
            && (!check.damaged.is_empty() || !check.recovered.is_empty())
        {
            self.space_cache.forget(destination.id()).await;
        }
        outcome
    }

    async fn verify_tree(
        &self,
        destination: &Destination,
        file: &RepositoryPath,
        expected: &Sha256,
        ctx: &TransferContext,
    ) -> Result<Option<arka_application::storage::dedup::TreeHealth>, StoreError> {
        self.verify_tree_impl(destination, file, expected, ctx)
            .await
    }

    async fn repair(
        &self,
        target: &Destination,
        sources: &[Destination],
        ctx: &TransferContext,
    ) -> Result<
        arka_application::storage::dedup::RepairOutcome,
        arka_application::storage::dedup::ReplicateError,
    > {
        let outcome = self.repair_impl(target, sources, ctx).await;
        self.space_cache.forget(target.id()).await;
        outcome
    }

    async fn export_zip(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
        sha256: &Sha256,
        folder: &Path,
        name: &str,
        ctx: &TransferContext,
    ) -> Result<arka_application::storage::dedup::ExportedZip, ArchiveError> {
        self.export_zip_impl(destination, tree, sha256, folder, name, ctx)
            .await
    }
}

impl DedupService {
    /// Opens the write holding `held` (the destination); every error path releases it.
    async fn open_for_write(
        &self,
        destination: &Destination,
        request: DedupWriteRequest,
        mut held: Held,
    ) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
        let objects = match self.d.stores.objects(destination).await {
            Ok(objects) => objects,
            Err(e) => {
                held.release().await;
                return Err(e.into());
            }
        };
        match held
            .take_repository(
                &self.d.repository_locks,
                &objects,
                &self.d.owner,
                &self.d.clock,
                RepositoryLockKind::Write,
            )
            .await
        {
            Ok(LockOutcome::Acquired) => {}
            Ok(LockOutcome::Held(holder)) => {
                held.release().await;
                return Err(DedupOpenError::InUse(holder.host));
            }
            Err(e) => {
                held.release().await;
                return Err(e.into());
            }
        }
        let prepared = self.prepare_write(destination, &request).await;
        let (repo, key, previous) = match prepared {
            Ok(prepared) => prepared,
            Err(e) => {
                held.release().await;
                return Err(e);
            }
        };
        // A failed start drops `held` with its parts, which releases it.
        let writer = DedupFileWriter::start(WriterParts {
            repo,
            keys: key.derive(),
            plan: request.plan,
            staging: request.staging.clone(),
            previous,
            tree_cache: self.tree_cache_dir(destination.id(), &request.plan.to_string()),
            held,
            clock: self.d.clock.clone(),
            destination: destination.id(),
            space_cache: self.space_cache.clone(),
        })
        .await?;
        Ok(Box::new(writer) as Box<dyn DedupWriter>)
    }

    /// What a write needs once the locks are held: the repository, its key and the previous
    /// tree of the plan.
    async fn prepare_write(
        &self,
        destination: &Destination,
        request: &DedupWriteRequest,
    ) -> Result<(Repo, arka_dedup::DedupKey, Option<PreviousTree>), DedupOpenError> {
        let repo = self
            .open(destination, true)
            .await?
            .ok_or_else(|| DedupOpenError::Format("repository not created".into()))?;
        // A repository is encrypted or not as a whole (format §1).
        let encrypts = destination.encryption().is_some();
        if repo.crypto.encrypted != encrypts {
            return Err(DedupOpenError::EncryptionChanged(repo.crypto.encrypted));
        }
        let key = self.write_key(&repo, destination).await?;
        match repo.objects.remove_orphans().await {
            Ok(0) => {}
            Ok(n) => tracing::info!(removed = n, "leftovers of interrupted writes removed"),
            Err(e) => tracing::warn!(error = %e, "leftovers not removed"),
        }
        if request.cancel.is_cancelled() {
            return Err(DedupOpenError::Cancelled);
        }
        let previous = match &request.previous {
            Some((version, tree)) => {
                self.previous(
                    &repo,
                    destination.id(),
                    request.plan,
                    *version,
                    tree,
                    &request.staging,
                )
                .await?
            }
            None => None,
        };
        Ok((repo, key, previous))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_space_cache_is_shared_and_forgotten_on_a_write() {
        let cache = SpaceCache::default();
        let id = DestinationId::new();
        assert_eq!(cache.get(id, 1).await, None);
        cache.put(id, 1, Some(RepositorySpace::new())).await;
        assert_eq!(cache.get(id, 1).await, Some(Some(RepositorySpace::new())));
        let clone = cache.clone();
        clone.forget(id).await;
        assert_eq!(
            cache.get(id, 1).await,
            None,
            "all holders see the invalidation"
        );
    }

    #[tokio::test]
    async fn the_space_cache_is_recomputed_when_the_catalog_changes() {
        let cache = SpaceCache::default();
        let id = DestinationId::new();
        let mut known = HashMap::new();
        known.insert("a.tree.zst".to_owned(), 1_u32);
        let before = SpaceCache::fingerprint_of(&known);
        cache.put(id, before, Some(RepositorySpace::new())).await;
        // A run catalogs a new tree: the cached space no longer applies.
        known.insert("b.tree.zst".to_owned(), 2);
        let after = SpaceCache::fingerprint_of(&known);
        assert_ne!(before, after);
        assert_eq!(cache.get(id, after).await, None);
        assert!(cache.get(id, before).await.is_some());
    }
}
