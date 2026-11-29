//! [`DedupService`]: the [`DedupRepositories`] of the app over the [`RepositoryObjects`] of
//! every destination family.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arka_application::ops::ports::{RepositoryScan, ScanOrigin, ScannedVersion, UnreadableFile};
use arka_application::ports::{
    ArchiveEntries, ArchiveError, Clock, IndexMeta, StoreError, TransferContext,
};
use arka_application::storage::dedup::{
    DedupOpenError, DedupRepositories, DedupWriteRequest, DedupWriter, FoundTree, TreeAdoption,
};
use arka_application::storage::objects::{
    LockOutcome, LockOwner, ObjectKey, ObjectPrefix, RepositoryLockKind, RepositoryLocks,
    RepositoryObjects,
};
use arka_application::storage::ports::DestinationStores;
use arka_dedup::cache::IndexCache;
use arka_dedup::tree::{TreeDedup, TreeReader, parse_chunks};
use arka_domain::catalog::{ContentsSummary, DedupStats, DedupStatsParts, RepositoryPath};
use arka_domain::shared::{ByteSize, DedupKeyId, DestinationId, RunId, Sha256, VersionId};
use arka_domain::storage::Destination;
use arka_domain::tasks::SourceKind;
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use super::keys::KeychainDedupKeys;
use super::reader::DedupEntries;
use super::repo::{
    Repo, blocking, check_format, dedup_error, initialise, key, lock, open_cache, read_all,
    read_config, sync_cache,
};
use super::writer::{
    DedupFileWriter, Held, PreviousRow, PreviousTree, WriterParts, spawn_refresher,
};
use crate::scheduling::DestinationLocks;
use crate::version_index::{close_index, file_counts, open_index, read_dedup, read_index_meta};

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
    pub clock: Arc<dyn Clock>,
}

/// The index cache of a repository (`repo_id`, the cache).
type OpenCache = ([u8; 16], Arc<Mutex<IndexCache>>);

/// See the module docs.
pub struct DedupService {
    pub(super) d: DedupServiceDeps,
    /// The index cache of each repository (one connection per repository in this process).
    caches: tokio::sync::Mutex<HashMap<DestinationId, OpenCache>>,
    /// The compaction running on each destination: a write that needs the destination
    /// cancels it (it gives the destination up and goes on later, SDD §10.16).
    pub(super) pruning: Mutex<HashMap<DestinationId, CancellationToken>>,
}

impl std::fmt::Debug for DedupService {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DedupService")
            .field("cache_root", &self.d.cache_root)
            .finish_non_exhaustive()
    }
}

/// What a tree says about its version.
struct TreeInfo {
    meta: IndexMeta,
    dedup: TreeDedup,
    files: u64,
    directories: u64,
    /// The distinct chunks it names.
    chunks: HashSet<arka_dedup::ChunkId>,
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

/// The SHA-256 of a local file (hex).
fn sha256_file(path: &Path) -> Result<String, StoreError> {
    crate::ops::hash_file(path).map_err(StoreError::Io)
}

/// A temporary file removed when dropped.
pub(super) struct Temp(pub(super) PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl DedupService {
    #[must_use]
    pub fn new(deps: DedupServiceDeps) -> Self {
        Self {
            d: deps,
            caches: tokio::sync::Mutex::new(HashMap::new()),
            pruning: Mutex::new(HashMap::new()),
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
            None if create => initialise(&*objects, self.d.clock.now()).await?,
            None => return Ok(None),
        };
        check_format(&config).map_err(DedupOpenError::Format)?;
        if config.encrypted {
            return Err(DedupOpenError::Encrypted);
        }
        let repo_id = config
            .repo_id_bytes()
            .map_err(|e| DedupOpenError::Format(e.to_string()))?;
        let cache = {
            let mut caches = self.caches.lock().await;
            match caches.get(&destination.id()) {
                Some((id, cache)) if *id == repo_id => cache.clone(),
                _ => {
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
        };
        sync_cache(&repo).await?;
        Ok(Some(repo))
    }

    /// A tree of the destination as a local file: in place on a volume, downloaded to
    /// `dir` otherwise (removed with the returned guard).
    pub(super) async fn fetch(
        objects: &dyn RepositoryObjects,
        object: &ObjectKey,
        dir: &Path,
    ) -> Result<(PathBuf, Option<Temp>), StoreError> {
        if let Some(local) = objects.local_path(object)
            && local.is_file()
        {
            return Ok((local, None));
        }
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", dir.display())))?;
        let path = dir.join(format!("{}.tree.zst", uuid::Uuid::now_v7()));
        let guard = Temp(path.clone());
        let bytes = read_all(objects, object).await?;
        tokio::fs::write(&path, bytes)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))?;
        Ok((path, Some(guard)))
    }

    /// Reads what a tree says (meta, `dedup` row, counts and chunks).
    async fn describe(compressed: &Path, dir: &Path) -> Result<TreeInfo, String> {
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

    /// The previous tree of a plan, for the change detection.
    async fn previous(
        repo: &Repo,
        version: VersionId,
        tree: &RepositoryPath,
        staging: &Path,
    ) -> Result<Option<PreviousTree>, StoreError> {
        tokio::fs::create_dir_all(staging)
            .await
            .map_err(|e| StoreError::Io(format!("{}: {e}", staging.display())))?;
        let object = key(tree.as_str())?;
        let (path, temp) = match Self::fetch(&*repo.objects, &object, staging).await {
            Ok(found) => found,
            Err(StoreError::NotFound(_)) => return Ok(None),
            Err(e) => return Err(e),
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
                            ctime: f.ctime,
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

    /// The `.sha256` of a tree (`None` if it has none).
    async fn sidecar(objects: &dyn RepositoryObjects, tree: &str) -> Option<String> {
        let object = key(&format!("{tree}.sha256")).ok()?;
        let bytes = read_all(objects, &object).await.ok()?;
        crate::ops::parse_sha256_sidecar(&String::from_utf8_lossy(&bytes))
    }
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
        if destination.encryption().is_some() {
            return Err(DedupOpenError::Encrypted);
        }
        let id = destination.id();
        // A compaction of this destination gives it up (it goes on later).
        if let Some(prune) = lock(&self.pruning).get(&id) {
            prune.cancel();
        }
        if !self
            .d
            .destination_locks
            .acquire(&[id], &request.cancel)
            .await
        {
            return Err(DedupOpenError::Cancelled);
        }
        let opened = self.open_for_write(destination, request).await;
        if opened.is_err() {
            self.d.destination_locks.release(&[id]);
        }
        opened
    }

    async fn open_version(
        &self,
        destination: &Destination,
        tree: &RepositoryPath,
        sha256: &Sha256,
        ctx: &TransferContext,
    ) -> Result<Box<dyn ArchiveEntries>, ArchiveError> {
        let unavailable = |e: StoreError| ArchiveError::Io(e.to_string());
        let repo = match self.open(destination, false).await {
            Ok(Some(repo)) => repo,
            Ok(None) => {
                return Err(ArchiveError::Corrupt(format!(
                    "{} no tiene repositorio de copias incrementales",
                    destination.name()
                )));
            }
            Err(e) => return Err(unavailable(to_open_error(e))),
        };
        if ctx.is_cancelled() {
            return Err(ArchiveError::Cancelled);
        }
        let keys = match self.d.keys.current().await {
            Ok(Some(key)) => Some(key.derive()),
            _ => None,
        };
        DedupEntries::open(
            repo,
            tree,
            sha256,
            keys,
            &self.scratch_dir(destination.id()),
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
                name.ends_with(".tree.zst") && !known.contains(name)
            })
            .collect();
        // Newest first (the names are timestamps).
        candidates.sort_unstable_by(|a, b| b.cmp(a));
        let dir = self.scratch_dir(destination.id());
        for candidate in candidates {
            let object = key(&candidate)?;
            let (path, _temp) = Self::fetch(&*repo.objects, &object, &dir).await?;
            let Ok(info) = Self::describe(&path, &dir).await else {
                continue;
            };
            if info.meta.backup.run_id != run.to_string() {
                continue;
            }
            let file =
                RepositoryPath::new(&candidate).map_err(|e| StoreError::Io(e.to_string()))?;
            let hashed_path = path.clone();
            let actual = blocking(move || sha256_file(&hashed_path)).await?;
            let size = tokio::fs::metadata(&path)
                .await
                .map(|m| m.len())
                .unwrap_or(0);
            let reason = match Self::sidecar(&*repo.objects, &candidate).await {
                None => Some("falta su fichero .sha256".to_owned()),
                Some(expected) if expected != actual => {
                    Some("el SHA-256 no coincide con su fichero .sha256".to_owned())
                }
                Some(_) => match Self::all_indexed(&repo, info.chunks.clone()).await? {
                    0 => None,
                    n => Some(format!("{n} fragmentos que nombra no están en el índice")),
                },
            };
            if let Some(reason) = reason {
                let _ = repo.objects.delete(&object).await;
                if let Ok(sidecar) = key(&format!("{candidate}.sha256")) {
                    let _ = repo.objects.delete(&sidecar).await;
                }
                return Ok(TreeAdoption::Discarded { file, reason });
            }
            let stats = stats_of(&info.dedup, size).map_err(StoreError::Io)?;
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
            return Ok(TreeAdoption::Coherent(FoundTree {
                file,
                tree_size: ByteSize::new(size),
                sha256: Sha256::new(&actual).map_err(|e| StoreError::Io(e.to_string()))?,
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
        let mut seen = HashSet::new();
        for folder in folders {
            let Ok(prefix) = ObjectPrefix::new(folder) else {
                continue;
            };
            for object in repo.objects.list(&prefix).await? {
                let name = object.key.file_name();
                if !name.ends_with(".tree.zst") || !seen.insert(object.key.clone()) {
                    continue;
                }
                let described: Result<ScannedVersion, String> = async {
                    let (path, _temp) = Self::fetch(&*repo.objects, &object.key, &dir)
                        .await
                        .map_err(|e| e.to_string())?;
                    let sha = match Self::sidecar(&*repo.objects, object.key.as_str()).await {
                        Some(hex) => hex,
                        None => {
                            let p = path.clone();
                            blocking(move || sha256_file(&p))
                                .await
                                .map_err(|e| e.to_string())?
                        }
                    };
                    let info = Self::describe(&path, &dir).await?;
                    let stats = stats_of(&info.dedup, object.size.bytes())?;
                    let b = &info.meta.backup;
                    Ok(ScannedVersion {
                        file: RepositoryPath::new(object.key.as_str())
                            .map_err(|e| e.to_string())?,
                        stored_size: object.size,
                        sha256: Sha256::new(&sha).map_err(|e| e.to_string())?,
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
                        sealed: None,
                        dedup: Some(stats),
                    })
                }
                .await;
                match described {
                    Ok(version) => out.versions.push(version),
                    Err(reason) => out.unreadable.push(UnreadableFile {
                        file: object.key.as_str().to_owned(),
                        reason,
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
        self.compact_impl(destination, cancel).await
    }
}

impl DedupService {
    async fn open_for_write(
        &self,
        destination: &Destination,
        request: DedupWriteRequest,
    ) -> Result<Box<dyn DedupWriter>, DedupOpenError> {
        let key = self
            .d
            .keys
            .current_or_create()
            .await
            .map_err(DedupOpenError::Key)?;
        let objects = self.d.stores.objects(destination).await?;
        match self
            .d
            .repository_locks
            .acquire(
                &*objects,
                &self.d.owner,
                RepositoryLockKind::Write,
                self.d.clock.now(),
            )
            .await?
        {
            LockOutcome::Acquired => {}
            LockOutcome::Held(holder) => return Err(DedupOpenError::InUse(holder.host)),
        }
        let refresher = CancellationToken::new();
        let held = Held {
            destination_locks: self.d.destination_locks.clone(),
            destination: destination.id(),
            repository_locks: self.d.repository_locks.clone(),
            owner: self.d.owner.clone(),
            objects: objects.clone(),
            refresher: refresher.clone(),
        };
        let started: Result<Box<dyn DedupWriter>, DedupOpenError> = async {
            let repo = self
                .open(destination, true)
                .await?
                .ok_or_else(|| DedupOpenError::Format("repository not created".into()))?;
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
                    Self::previous(&repo, *version, tree, &request.staging).await?
                }
                None => None,
            };
            let writer = DedupFileWriter::start(WriterParts {
                repo,
                keys: key.derive(),
                plan: request.plan,
                staging: request.staging.clone(),
                previous,
                held: Held {
                    destination_locks: held.destination_locks.clone(),
                    destination: held.destination,
                    repository_locks: held.repository_locks.clone(),
                    owner: held.owner.clone(),
                    objects: held.objects.clone(),
                    refresher: held.refresher.clone(),
                },
                clock: self.d.clock.clone(),
            })
            .await?;
            Ok(Box::new(writer) as Box<dyn DedupWriter>)
        }
        .await;
        match started {
            Ok(writer) => {
                spawn_refresher(
                    self.d.repository_locks.clone(),
                    objects,
                    self.d.owner.clone(),
                    self.d.clock.clone(),
                    RepositoryLockKind::Write,
                    refresher,
                );
                Ok(writer)
            }
            Err(e) => {
                // The destination lock is released by `begin_write`.
                held.refresher.cancel();
                let _ = self
                    .d
                    .repository_locks
                    .release(&*held.objects, &held.owner)
                    .await;
                Err(e)
            }
        }
    }
}
