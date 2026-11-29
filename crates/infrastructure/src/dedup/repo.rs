//! One repository as this computer sees it: its objects, its `repo.json` and its local
//! index cache, brought up to date with the segments of the destination.

use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arka_application::ports::{StoreError, TransferContext};
use arka_application::storage::objects::{ObjectKey, ObjectPrefix, RepositoryObjects};
use arka_dedup::cache::IndexCache;
use arka_dedup::repo::{INDEX_DIR, RECOVERY_FILE, REPO_FILE, RepoConfig};
use arka_dedup::segment::Segment;
use arka_dedup::{DedupError, FORMAT_VERSION};
use chrono::{DateTime, Utc};
use futures::AsyncReadExt;
use tokio_util::sync::CancellationToken;

/// Largest small object read whole (`repo.json`, a segment).
const MAX_SMALL: u64 = 4 * 1024 * 1024 * 1024;

/// What `.arka/dedup/RECOVERY.md` says (ADR-013 §8).
const RECOVERY: &str = "# Copias incrementales de Arka / Arka incremental backups\n\n\
Esta carpeta guarda las copias incrementales (deduplicadas) de Arka: paquetes de fragmentos \
(`packs/`), el índice (`index/`) y, en la carpeta de cada tarea, el árbol de cada versión \
(`*.tree.zst`). El formato es abierto: `docs/format/arka-dedup-1.md` en el repositorio \
público de Arka. Para recuperar sin Arka, descarga `arka-restore` de las releases de Arka y \
ejecuta `arka-restore list <carpeta>` y `arka-restore restore <carpeta> <versión> <destino>`.\n\n\
This folder holds Arka's incremental (deduplicated) backups: packs of chunks (`packs/`), the \
index (`index/`) and, in the folder of each task, the tree of each version (`*.tree.zst`). \
The format is open: `docs/format/arka-dedup-1.md` in Arka's public repository. To recover \
without Arka, download `arka-restore` from Arka's releases and run \
`arka-restore list <folder>` and `arka-restore restore <folder> <version> <target>`.\n";

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A format error as a store error.
pub(crate) fn dedup_error(e: DedupError) -> StoreError {
    match e {
        DedupError::Io(e) if e.kind() == std::io::ErrorKind::StorageFull => {
            StoreError::DiskFull(e.to_string())
        }
        other => StoreError::Io(other.to_string()),
    }
}

/// Runs `f` in a blocking thread.
pub(crate) async fn blocking<T, F>(f: F) -> Result<T, StoreError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, StoreError> + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| StoreError::Io(format!("blocking task failed: {e}")))?
}

pub(crate) fn key(raw: &str) -> Result<ObjectKey, StoreError> {
    ObjectKey::new(raw)
}

/// Reads a whole (small) object.
pub(crate) async fn read_all(
    objects: &dyn RepositoryObjects,
    key: &ObjectKey,
) -> Result<Vec<u8>, StoreError> {
    let ctx = TransferContext::detached(CancellationToken::new());
    let mut reader = objects.get(key, &ctx).await?;
    let mut out = Vec::new();
    (&mut reader)
        .take(MAX_SMALL)
        .read_to_end(&mut out)
        .await
        .map_err(|e| StoreError::Io(format!("{key}: {e}")))?;
    Ok(out)
}

/// An open repository.
#[derive(Clone)]
pub(crate) struct Repo {
    pub objects: Arc<dyn RepositoryObjects>,
    pub repo_id: [u8; 16],
    pub cache: Arc<Mutex<IndexCache>>,
}

/// Reads `repo.json` (`None`: there is no repository yet).
pub(crate) async fn read_config(
    objects: &dyn RepositoryObjects,
) -> Result<Option<RepoConfig>, StoreError> {
    match read_all(objects, &key(REPO_FILE)?).await {
        Ok(bytes) => RepoConfig::from_json(&bytes)
            .map(Some)
            .map_err(|e| StoreError::Io(format!("repo.json: {e}"))),
        Err(StoreError::NotFound(_)) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Creates the repository: `repo.json` (written once) and `RECOVERY.md`.
pub(crate) async fn initialise(
    objects: &dyn RepositoryObjects,
    now: DateTime<Utc>,
) -> Result<RepoConfig, StoreError> {
    let repo_id = uuid::Uuid::now_v7().into_bytes();
    let config = RepoConfig::new(repo_id, now, false);
    let json = config.to_json().map_err(dedup_error)?;
    objects
        .put_bytes(&key(RECOVERY_FILE)?, RECOVERY.as_bytes().to_vec())
        .await?;
    objects.put_bytes(&key(REPO_FILE)?, json).await?;
    tracing::info!(repo_id = %arka_dedup::repo::uuid_text(&repo_id), "deduplicated repository initialised");
    Ok(config)
}

/// Whether this Arka can read and write a repository of this `repo.json`.
pub(crate) fn check_format(config: &RepoConfig) -> Result<(), String> {
    if config.format_version > FORMAT_VERSION {
        return Err(format!(
            "formato {} (este Arka conoce hasta el {FORMAT_VERSION})",
            config.format_version
        ));
    }
    Ok(())
}

/// Opens (or rebuilds) the local index cache of a repository.
pub(crate) fn open_cache(path: &Path, repo_id: [u8; 16]) -> Result<IndexCache, StoreError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| StoreError::Io(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
        }
    }
    match IndexCache::open(path, repo_id) {
        Ok(cache) => Ok(cache),
        Err(DedupError::CacheMismatch | DedupError::Unsupported { .. } | DedupError::Sqlite(_)) => {
            // Another repository (or a damaged cache): rebuilt from the segments.
            for suffix in ["", "-wal", "-shm"] {
                let mut p = path.as_os_str().to_owned();
                p.push(suffix);
                let _ = std::fs::remove_file(p);
            }
            IndexCache::open(path, repo_id).map_err(dedup_error)
        }
        Err(e) => Err(dedup_error(e)),
    }
}

/// Takes in the segments of the destination that the cache does not know and forgets the
/// ones that are gone (a compaction consolidated them).
pub(crate) async fn sync_cache(repo: &Repo) -> Result<(), StoreError> {
    let listed = repo.objects.list(&ObjectPrefix::new(INDEX_DIR)?).await?;
    let names: Vec<String> = listed
        .iter()
        .map(|o| o.key.file_name().to_owned())
        .filter(|n| n.ends_with(".idx"))
        .collect();
    let cache = repo.cache.clone();
    let known = blocking(move || lock(&cache).segments().map_err(dedup_error)).await?;
    for name in names.iter().filter(|n| !known.contains(n)) {
        let bytes = read_all(&*repo.objects, &key(&arka_dedup::repo::segment_path(name))?).await?;
        let segment = match Segment::decode(&bytes) {
            Ok(s) if s.repo_id == repo.repo_id => s,
            Ok(_) => {
                tracing::warn!(segment = %name, "segment of another repository ignored");
                continue;
            }
            Err(e) => {
                tracing::warn!(segment = %name, error = %e, "damaged segment ignored");
                continue;
            }
        };
        let cache = repo.cache.clone();
        let name = name.clone();
        blocking(move || {
            lock(&cache)
                .apply_segment(&name, &segment)
                .map_err(dedup_error)
        })
        .await?;
    }
    let gone: Vec<String> = known.into_iter().filter(|n| !names.contains(n)).collect();
    if !gone.is_empty() {
        let cache = repo.cache.clone();
        blocking(move || {
            let mut cache = lock(&cache);
            for name in &gone {
                cache.forget_segment(name).map_err(dedup_error)?;
            }
            cache.discard_unconfirmed().map_err(dedup_error)?;
            Ok(())
        })
        .await?;
    }
    Ok(())
}
