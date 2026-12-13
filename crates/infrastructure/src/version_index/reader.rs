//! [`VersionIndexReader`] over SQLite, read-only, on the sidecar of each version.
//!
//! Locating the index of a version:
//! 1. the sidecar next to the zip (`DestinationStore::index_file`);
//! 2. if it is missing, the copy inside the zip (`.arka/index.sqlite`) is extracted next to
//!    the zip under a temporary name and renamed: the sidecar is regenerated. If the
//!    destination cannot be written (a locked pen drive) the copy goes to a private temporary
//!    folder instead;
//! 3. a zip without that entry is a version made before the index: `None`.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use arka_application::ports::{
    DestinationStore, DirScope, FileChange, FileDiff, FilePattern, INDEX_FORMAT_VERSION,
    INDEX_ZIP_ENTRY, IndexBackup, IndexComparison, IndexDirEntry, IndexError, IndexFile,
    IndexFileKind, IndexFileStatus, IndexHost, IndexIgnoreFile, IndexLogLine, IndexMeta,
    IndexObject, IndexPhase, IndexPlan, IndexReport, IndexServer, IndexTable, IndexTreeStats,
    IndexWarning, PageRequest, TableDiff, VersionIndexReader,
};
use arka_domain::catalog::RepositoryPath;
use arka_engines::PathFilter;
use async_trait::async_trait;
use sha2::Digest;
use sqlx::sqlite::{SqliteConnectOptions, SqliteRow};
use sqlx::{Connection, Row, SqliteConnection};

use super::{db_error, io_error, time, to_i64, to_u64};

/// Largest files listed by the report.
const LARGEST: i64 = 10;
/// Rows read per page when a whole table is scanned (keyset pagination by path).
const PAGE: i64 = 5000;
/// The fallback cache of extracted indexes never grows past this.
const MAX_CACHE: u64 = 2 * 1024 * 1024 * 1024;
/// An extracted index not read for this long is removed on the next start.
const MAX_AGE_SECS: u64 = 30 * 24 * 60 * 60;

/// Columns of `files`, in the order [`file_from_row`] reads them.
const FILE_COLUMNS: &str = "path, kind, size, mode, uid, gid, owner, group_name, mtime, ctime, \
                            btime, atime, symlink_target, sha256, crc32, zip_entry, stored_size, \
                            status, note";

/// Statuses of the files inside the zip.
const IN_ZIP: &str = "status IN ('stored', 'changed')";

/// The [`VersionIndexReader`] of the app over the versions of a destination of this computer.
#[derive(Clone)]
pub struct SqliteIndexReader {
    destination: Arc<dyn DestinationStore>,
    /// Where indexes extracted from a zip go when the destination cannot be written.
    fallback_dir: PathBuf,
    /// The cache is pruned once per reader, on its first extraction.
    pruned: Arc<AtomicBool>,
}

impl std::fmt::Debug for SqliteIndexReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SqliteIndexReader")
            .field("fallback_dir", &self.fallback_dir)
            .finish_non_exhaustive()
    }
}

impl SqliteIndexReader {
    #[must_use]
    pub fn new(destination: Arc<dyn DestinationStore>) -> Self {
        Self {
            destination,
            fallback_dir: std::env::temp_dir().join("arka-index"),
            pruned: Arc::new(AtomicBool::new(false)),
        }
    }

    #[must_use]
    pub fn with_fallback_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.fallback_dir = dir.into();
        self
    }

    /// The name of an extracted index in the fallback folder: a hash of the **absolute file**
    /// when the destination is a volume of this computer (unique per destination and folder)
    /// or of the version path otherwise. Two destinations with the same relative path never
    /// share an index, and `a/b` and `a_b` do not collide either.
    fn cache_name(&self, version: &RepositoryPath) -> String {
        let scope = self.destination.local_file(version).map_or_else(
            || format!("remote:{}", version.as_str()),
            |path| format!("local:{}", path.display()),
        );
        cache_file_name(&scope)
    }

    /// Creates the fallback folder private to this user (`0700`).
    async fn prepare_dir(&self) -> Result<(), IndexError> {
        tokio::fs::create_dir_all(&self.fallback_dir)
            .await
            .map_err(|e| io_error(&e, &self.fallback_dir))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(
                &self.fallback_dir,
                std::fs::Permissions::from_mode(0o700),
            );
        }
        Ok(())
    }

    /// Removes the leftover temporaries and what nobody read for a month, and keeps the
    /// folder under [`MAX_CACHE`]. Best effort; once per reader.
    async fn prune(&self) {
        if self.pruned.swap(true, Ordering::SeqCst) {
            return;
        }
        let dir = self.fallback_dir.clone();
        let _ = tokio::task::spawn_blocking(move || prune_dir(&dir)).await;
    }

    /// A unique temporary next to `out`: two concurrent extractions never write the same one.
    fn unique_tmp(&self, out: &Path) -> PathBuf {
        let name = out
            .file_name()
            .map_or_else(|| "index".to_owned(), |n| n.to_string_lossy().into_owned());
        self.fallback_dir
            .join(format!(".{name}.{}.tmp", uuid::Uuid::now_v7()))
    }

    fn sidecar(&self, version: &RepositoryPath) -> Result<PathBuf, IndexError> {
        self.destination
            .index_file(version)
            .ok_or_else(|| IndexError::Unavailable(format!("{version} is not on this computer")))
    }

    /// The sidecar if it exists (never touches the zip). A tree is its own index.
    async fn existing_sidecar(
        &self,
        version: &RepositoryPath,
    ) -> Result<Option<PathBuf>, IndexError> {
        if is_tree(version) {
            return self.tree(version).await;
        }
        let path = self.sidecar(version)?;
        Ok(tokio::fs::try_exists(&path)
            .await
            .unwrap_or(false)
            .then_some(path))
    }

    /// The index of a deduplicated version: its tree (ADR-013), decompressed once to the
    /// private folder (trees never change under their name). `None` if it is gone.
    async fn tree(&self, version: &RepositoryPath) -> Result<Option<PathBuf>, IndexError> {
        let out = self.fallback_dir.join(self.cache_name(version));
        if tokio::fs::try_exists(&out).await.unwrap_or(false) {
            return Ok(Some(out));
        }
        self.prepare_dir().await?;
        self.prune().await;
        // In place on a volume of this computer; downloaded otherwise.
        let local = self.destination.local_file(version).filter(|p| p.is_file());
        let compressed = if let Some(local) = local {
            local
        } else {
            let mut reader = match self.destination.open(version).await {
                Ok(r) => r,
                Err(arka_application::ports::StoreError::NotFound(_)) => return Ok(None),
                Err(e) => return Err(IndexError::Unavailable(e.to_string())),
            };
            let download = self.unique_tmp(&out);
            let mut file = tokio::fs::File::create(&download)
                .await
                .map_err(|e| io_error(&e, &download))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&download, std::fs::Permissions::from_mode(0o600));
            }
            let mut buf = vec![0u8; 256 * 1024];
            loop {
                let n = futures::AsyncReadExt::read(&mut reader, &mut buf)
                    .await
                    .map_err(|e| IndexError::Io(e.to_string()))?;
                if n == 0 {
                    break;
                }
                tokio::io::AsyncWriteExt::write_all(&mut file, buf.get(..n).unwrap_or_default())
                    .await
                    .map_err(|e| io_error(&e, &download))?;
            }
            tokio::io::AsyncWriteExt::flush(&mut file)
                .await
                .map_err(|e| io_error(&e, &download))?;
            download
        };
        let downloaded = compressed.extension().is_some_and(|e| e == "tmp");
        let (src, dst) = (compressed.clone(), out.clone());
        let extracted = tokio::task::spawn_blocking(move || {
            let name = dst
                .file_name()
                .map_or_else(|| "tree".to_owned(), |n| n.to_string_lossy().into_owned());
            let tmp = dst.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::now_v7()));
            let result = (|| {
                let file = std::fs::File::open(&src).map_err(|e| io_error(&e, &src))?;
                arka_dedup::tree::extract(std::io::BufReader::new(file), &tmp)
                    .map_err(|e| IndexError::Corrupt(e.to_string()))?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                std::fs::rename(&tmp, &dst).map_err(|e| io_error(&e, &dst))
            })();
            if result.is_err() {
                let _ = std::fs::remove_file(&tmp);
            }
            result
        })
        .await
        .map_err(|e| IndexError::Io(format!("tree extraction failed: {e}")));
        if downloaded {
            let _ = tokio::fs::remove_file(&compressed).await;
        }
        extracted??;
        Ok(Some(out))
    }

    /// The index file of a version: the sidecar, or regenerated from the zip.
    async fn locate(&self, version: &RepositoryPath) -> Result<Option<PathBuf>, IndexError> {
        if is_tree(version) {
            return self.tree(version).await;
        }
        if let Some(path) = self.existing_sidecar(version).await? {
            return Ok(Some(path));
        }
        // Kept only encrypted: its encrypted sidecar, decrypted (SDD §12.3, §16.1).
        if self
            .destination
            .local_file(version)
            .is_none_or(|zip| !zip.exists())
        {
            match self.destination.decrypted_index(version).await {
                Ok(Some(path)) => return Ok(Some(path)),
                Ok(None) => {}
                Err(arka_application::ports::StoreError::Locked(id)) => {
                    return Err(IndexError::Unavailable(format!("destination_locked:{id}")));
                }
                Err(e) => {
                    tracing::debug!(version = %version, error = %e, "encrypted index not read")
                }
            }
        }
        let Some(zip) = self.destination.local_file(version) else {
            return Err(IndexError::Unavailable(format!(
                "{version} is not on this computer"
            )));
        };
        if !tokio::fs::try_exists(&zip).await.unwrap_or(false) {
            return Ok(None);
        }
        let sidecar = self.sidecar(version)?;
        match extract(&zip, &sidecar).await {
            Ok(found) => {
                if found {
                    tracing::info!(version = %version, "sidecar index regenerated from the zip");
                }
                Ok(found.then_some(sidecar))
            }
            Err(e) => {
                tracing::warn!(version = %version, error = %e, "sidecar index not regenerated; using a temporary copy");
                self.prepare_dir().await?;
                self.prune().await;
                let copy = self.fallback_dir.join(self.cache_name(version));
                Ok(extract(&zip, &copy).await?.then_some(copy))
            }
        }
    }
}

/// A deduplicated version (`<version>.tree.zst`, ADR-013).
fn is_tree(version: &RepositoryPath) -> bool {
    arka_dedup::repo::version_of_tree(version.file_name()).is_some()
        && !version.file_name().ends_with(".age")
}

/// Extracts the index of `zip` to `dest` atomically (a temporary unique to this attempt, then
/// a rename): two concurrent reads of the same version never publish a partial file.
async fn extract(zip: &Path, dest: &Path) -> Result<bool, IndexError> {
    let (zip, dest) = (zip.to_owned(), dest.to_owned());
    tokio::task::spawn_blocking(move || {
        let name = dest
            .file_name()
            .map_or_else(|| "index".to_owned(), |n| n.to_string_lossy().into_owned());
        let tmp = dest.with_file_name(format!(".{name}.{}.tmp", uuid::Uuid::now_v7()));
        let found = arka_engines::archive::extract_entry(&zip, INDEX_ZIP_ENTRY, &tmp).map_err(
            |e| match e {
                arka_engines::EngineError::CorruptArchive(m) => IndexError::Corrupt(m),
                other => IndexError::Io(other.to_string()),
            },
        );
        match found {
            Ok(true) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                std::fs::rename(&tmp, &dest).map_err(|e| {
                    let _ = std::fs::remove_file(&tmp);
                    io_error(&e, &dest)
                })?;
                Ok(true)
            }
            Ok(false) => Ok(false),
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    })
    .await
    .map_err(|e| IndexError::Io(format!("index extraction failed: {e}")))?
}

/// The name of an extracted index in the fallback folder: a hash of the scope (the absolute
/// file when the destination is a volume, the version path otherwise).
fn cache_file_name(scope: &str) -> String {
    let digest = sha2::Sha256::digest(scope.as_bytes());
    format!("{}.sqlite", arka_dedup::hex::encode(&digest))
}

/// Leftover temporaries out, then what nobody read for [`MAX_AGE_SECS`], then the oldest
/// until the folder fits in [`MAX_CACHE`]. Best effort.
fn prune_dir(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let now = std::time::SystemTime::now();
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".tmp") {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        if !name.ends_with(".sqlite") {
            continue;
        }
        let modified = meta.modified().unwrap_or(now);
        let age = now.duration_since(modified).map_or(0, |d| d.as_secs());
        if age > MAX_AGE_SECS {
            let _ = std::fs::remove_file(&path);
            continue;
        }
        files.push((modified, meta.len(), path));
    }
    let mut total: u64 = files.iter().map(|(_, len, _)| *len).sum();
    if total <= MAX_CACHE {
        return;
    }
    files.sort_by_key(|(modified, _, _)| *modified);
    for (_, len, path) in files {
        if total <= MAX_CACHE {
            break;
        }
        if std::fs::remove_file(&path).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}

/// Opens an index read-only and checks its format.
pub(crate) async fn open(path: &Path) -> Result<SqliteConnection, IndexError> {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(true)
        .immutable(true);
    let mut conn = SqliteConnection::connect_with(&options)
        .await
        .map_err(|e| db_error(&e))?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut conn)
        .await
        .map_err(|e| db_error(&e))?;
    let version = u32::try_from(version).unwrap_or(0);
    if version == 0 {
        return Err(IndexError::Corrupt(format!(
            "{} is not a finished index of Arka",
            path.display()
        )));
    }
    // A version tree (format 3, ADR-013) is this index with the chunks of every file.
    if version > INDEX_FORMAT_VERSION && i64::from(version) != arka_dedup::tree::USER_VERSION {
        return Err(IndexError::UnsupportedFormat(version));
    }
    Ok(conn)
}

fn file_from_row(r: &SqliteRow) -> IndexFile {
    let status: String = r.get(17);
    let opt_u32 = |i: usize| {
        r.get::<Option<i64>, _>(i)
            .and_then(|v| u32::try_from(v).ok())
    };
    IndexFile {
        path: r.get(0),
        kind: IndexFileKind::parse(r.get::<&str, _>(1)),
        size: u64::try_from(r.get::<i64, _>(2)).unwrap_or(0),
        mode: opt_u32(3),
        uid: opt_u32(4),
        gid: opt_u32(5),
        owner: r.get(6),
        group_name: r.get(7),
        mtime: time(r.get(8)),
        ctime: time(r.get(9)),
        btime: time(r.get(10)),
        atime: time(r.get(11)),
        symlink_target: r.get(12),
        sha256: r.get(13),
        crc32: opt_u32(14),
        zip_entry: r.get(15),
        stored_size: to_u64(r.get(16)),
        status: IndexFileStatus::parse(&status).unwrap_or(IndexFileStatus::Stored),
        note: r.get(18),
    }
}

pub(crate) async fn read_meta(conn: &mut SqliteConnection) -> Result<IndexMeta, IndexError> {
    let e = |e: sqlx::Error| db_error(&e);
    let format: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *conn)
        .await
        .map_err(e)?;
    // Format 1 has no ignore files (SDD §6.3.2).
    let ignored = if format >= 2 {
        "ignored_files, ignored_bytes, ignored_dirs"
    } else {
        "0, 0, 0"
    };
    let backup = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT version_id, run_id, created_at, finished_at, kind, \"trigger\", app_version, \
         format_version, compression, encryption, original_bytes, stored_bytes, \
         sha256_of_content, warnings, {ignored} FROM backup LIMIT 1"
    )))
    .fetch_optional(&mut *conn)
    .await
    .map_err(e)?
    .map(|r| IndexBackup {
        version_id: r.get(0),
        run_id: r.get(1),
        created_at: time(r.get(2)),
        finished_at: time(r.get(3)),
        kind: r.get(4),
        trigger: r.get::<Option<String>, _>(5).unwrap_or_default(),
        app_version: r.get::<Option<String>, _>(6).unwrap_or_default(),
        format_version: u32::try_from(r.get::<i64, _>(7)).unwrap_or(0),
        compression: r.get::<Option<String>, _>(8).unwrap_or_default(),
        encryption: r.get(9),
        original_bytes: to_u64(r.get(10)).unwrap_or(0),
        stored_bytes: to_u64(r.get(11)),
        sha256_of_content: r.get(12),
        warnings: u32::try_from(r.get::<i64, _>(13)).unwrap_or(0),
        ignored_files: to_u64(r.get(14)).unwrap_or(0),
        ignored_bytes: to_u64(r.get(15)).unwrap_or(0),
        ignored_dirs: to_u64(r.get(16)).unwrap_or(0),
    })
    .unwrap_or_default();
    let host = sqlx::query("SELECT name, os, os_version, model FROM host LIMIT 1")
        .fetch_optional(&mut *conn)
        .await
        .map_err(e)?
        .map(|r| IndexHost {
            name: r.get::<Option<String>, _>(0).unwrap_or_default(),
            os: r.get::<Option<String>, _>(1).unwrap_or_default(),
            os_version: r.get(2),
            model: r.get(3),
        })
        .unwrap_or_default();
    let server = sqlx::query(
        "SELECT id, name, host, group_name, access_kind, server_version, latency_ms FROM server \
         LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(e)?
    .map(|r| IndexServer {
        id: r.get::<Option<String>, _>(0).unwrap_or_default(),
        name: r.get::<Option<String>, _>(1).unwrap_or_default(),
        host: r.get::<Option<String>, _>(2).unwrap_or_default(),
        group_name: r.get(3),
        access_kind: r.get::<Option<String>, _>(4).unwrap_or_default(),
        server_version: r.get(5),
        latency_ms: r
            .get::<Option<i64>, _>(6)
            .and_then(|v| u32::try_from(v).ok()),
    })
    .unwrap_or_default();
    let plan = sqlx::query(
        "SELECT id, name, source_json, schedule_json, retention_json, options_json \
         FROM plan_snapshot LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(e)?
    .map(|r| IndexPlan {
        id: r.get::<Option<String>, _>(0).unwrap_or_default(),
        name: r.get::<Option<String>, _>(1).unwrap_or_default(),
        source_json: r.get::<Option<String>, _>(2).unwrap_or_default(),
        schedule_json: r.get(3),
        retention_json: r.get::<Option<String>, _>(4).unwrap_or_default(),
        options_json: r.get::<Option<String>, _>(5).unwrap_or_default(),
    })
    .unwrap_or_default();
    let phases = sqlx::query(
        "SELECT phase, attempt, started_at, finished_at, bytes, items, outcome FROM phases \
         ORDER BY rowid",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(e)?
    .iter()
    .map(|r| IndexPhase {
        phase: r.get(0),
        attempt: u8::try_from(r.get::<Option<i64>, _>(1).unwrap_or(1)).unwrap_or(1),
        started_at: time(r.get(2)).unwrap_or_default(),
        finished_at: time(r.get(3)),
        bytes: to_u64(r.get(4)).unwrap_or(0),
        items: to_u64(r.get(5)).unwrap_or(0),
        outcome: r.get(6),
    })
    .collect();
    let tables = sqlx::query(
        "SELECT \"schema\", name, kind, engine, collation, \"rows\", data_bytes, index_bytes, \
         dump_bytes, dump_sha256, create_sql FROM db_tables ORDER BY rowid",
    )
    .fetch_all(&mut *conn)
    .await
    .map_err(e)?
    .iter()
    .map(|r| IndexTable {
        schema: r.get(0),
        name: r.get(1),
        kind: r.get(2),
        engine: r.get(3),
        collation: r.get(4),
        rows: to_u64(r.get(5)),
        data_bytes: to_u64(r.get(6)),
        index_bytes: to_u64(r.get(7)),
        dump_bytes: to_u64(r.get(8)),
        dump_sha256: r.get(9),
        create_sql: r.get(10),
    })
    .collect();
    let objects =
        sqlx::query("SELECT kind, name, definition_sha256, definer FROM db_objects ORDER BY rowid")
            .fetch_all(&mut *conn)
            .await
            .map_err(e)?
            .iter()
            .map(|r| IndexObject {
                kind: r.get(0),
                name: r.get(1),
                definition_sha256: r.get(2),
                definer: r.get(3),
            })
            .collect();
    let warnings = sqlx::query("SELECT at, code, path, message FROM warnings ORDER BY rowid")
        .fetch_all(&mut *conn)
        .await
        .map_err(e)?
        .iter()
        .map(|r| IndexWarning {
            at: time(r.get(0)).unwrap_or_default(),
            code: r.get(1),
            path: r.get(2),
            message: r.get(3),
        })
        .collect();
    let ignore_files = if format >= 2 {
        sqlx::query("SELECT path, sha256, rules FROM ignore_files ORDER BY path")
            .fetch_all(&mut *conn)
            .await
            .map_err(e)?
            .iter()
            .map(|r| IndexIgnoreFile {
                path: r.get(0),
                sha256: r.get(1),
                rules: r.get(2),
            })
            .collect()
    } else {
        Vec::new()
    };
    let log = sqlx::query("SELECT at, level, message FROM log ORDER BY rowid")
        .fetch_all(&mut *conn)
        .await
        .map_err(e)?
        .iter()
        .map(|r| IndexLogLine {
            at: time(r.get(0)).unwrap_or_default(),
            level: r.get(1),
            message: r.get(2),
        })
        .collect();
    Ok(IndexMeta {
        backup,
        host,
        server,
        plan,
        phases,
        tables,
        objects,
        warnings,
        log,
        ignore_files,
    })
}

/// Extension of a path for the statistics (`""` = none; hidden files have none).
fn extension(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.len() <= 12 => {
            ext.to_lowercase()
        }
        _ => String::new(),
    }
}

async fn tree_stats(conn: &mut SqliteConnection) -> Result<IndexTreeStats, IndexError> {
    let mut stats = IndexTreeStats::default();
    let mut by_ext: HashMap<String, (u64, u64)> = HashMap::new();
    let mut by_status: BTreeMap<IndexFileStatus, u64> = BTreeMap::new();
    let mut after = String::new();
    loop {
        let rows = sqlx::query(
            "SELECT path, kind, size, status, ctime IS NOT NULL, btime IS NOT NULL FROM files \
             WHERE path > ? ORDER BY path LIMIT ?",
        )
        .bind(&after)
        .bind(PAGE)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| db_error(&e))?;
        let Some(last) = rows.last() else {
            break;
        };
        after = last.get(0);
        for r in &rows {
            let path: &str = r.get(0);
            let kind = IndexFileKind::parse(r.get::<&str, _>(1));
            let size = u64::try_from(r.get::<i64, _>(2)).unwrap_or(0);
            let status =
                IndexFileStatus::parse(r.get::<&str, _>(3)).unwrap_or(IndexFileStatus::Stored);
            stats.has_ctime |= r.get::<bool, _>(4);
            stats.has_btime |= r.get::<bool, _>(5);
            *by_status.entry(status).or_default() += 1;
            match kind {
                IndexFileKind::Dir => stats.directories += 1,
                IndexFileKind::Symlink => stats.symlinks += 1,
                IndexFileKind::File if status.is_in_zip() => {
                    stats.files += 1;
                    stats.bytes += size;
                    let slot = by_ext.entry(extension(path)).or_default();
                    slot.0 += 1;
                    slot.1 += size;
                }
                IndexFileKind::File => {}
            }
        }
    }
    let mut by_ext: Vec<(String, u64, u64)> =
        by_ext.into_iter().map(|(e, (n, b))| (e, n, b)).collect();
    by_ext.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
    stats.by_extension = by_ext;
    stats.by_status = by_status.into_iter().collect();
    stats.largest = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {FILE_COLUMNS} FROM files WHERE kind = 'file' AND {IN_ZIP} \
         ORDER BY size DESC, path LIMIT ?"
    )))
    .bind(LARGEST)
    .fetch_all(&mut *conn)
    .await
    .map_err(|e| db_error(&e))?
    .iter()
    .map(file_from_row)
    .collect();
    Ok(stats)
}

/// `[low, high)` of the paths below `prefix` (`""` = everything: a BLOB sorts after any
/// text in SQLite).
fn prefix_bounds(prefix: &str) -> (String, Vec<u8>) {
    if prefix.is_empty() {
        (String::new(), vec![0xFF])
    } else {
        let mut high = prefix.as_bytes().to_vec();
        high.extend_from_slice("\u{10FFFF}".as_bytes());
        (prefix.to_owned(), high)
    }
}

/// The upper bound of a range of paths.
enum Bound {
    Text(String),
    Blob(Vec<u8>),
}

type SqliteQuery<'q> = sqlx::query::Query<'q, sqlx::Sqlite, sqlx::sqlite::SqliteArguments>;

impl Bound {
    fn bind<'q>(&self, q: SqliteQuery<'q>) -> SqliteQuery<'q> {
        match self {
            Self::Text(t) => q.bind(t.clone()),
            Self::Blob(b) => q.bind(b.clone()),
        }
    }
}

async fn list_dir(
    conn: &mut SqliteConnection,
    dir: &str,
    scope: DirScope,
) -> Result<Vec<IndexDirEntry>, IndexError> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let (low, high) = prefix_bounds(&prefix);
    let high_text = String::from_utf8(high.clone()).ok();
    let start = i64::try_from(prefix.chars().count() + 1).unwrap_or(i64::MAX);
    let scope_sql = match scope {
        DirScope::InZip => format!(" AND {IN_ZIP}"),
        DirScope::All => String::new(),
    };
    // The upper bound as TEXT for a real prefix, as a BLOB for the root.
    let high_bound = match &high_text {
        Some(text) if !prefix.is_empty() => Bound::Text(text.clone()),
        _ => Bound::Blob(high.clone()),
    };
    let rest = "substr(path, ?3)";
    let aggregate = format!(
        "SELECT CASE WHEN instr({rest}, '/') = 0 THEN {rest} \
                ELSE substr({rest}, 1, instr({rest}, '/') - 1) END AS name, \
                MAX(instr({rest}, '/') > 0 OR kind = 'dir') AS is_dir, \
                SUM(CASE WHEN kind = 'file' AND {IN_ZIP} THEN size ELSE 0 END), \
                SUM(kind = 'file' AND {IN_ZIP}) \
         FROM files WHERE path >= ?1 AND path < ?2{scope_sql} GROUP BY name"
    );
    let groups = high_bound
        .bind(sqlx::query(sqlx::AssertSqlSafe((aggregate).as_str())).bind(low.clone()))
        .bind(start)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| db_error(&e))?;
    let direct = format!(
        "SELECT {FILE_COLUMNS} FROM files WHERE path >= ?1 AND path < ?2 \
         AND instr({rest}, '/') = 0{scope_sql}"
    );
    let own: HashMap<String, IndexFile> = high_bound
        .bind(sqlx::query(sqlx::AssertSqlSafe((direct).as_str())).bind(low))
        .bind(start)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| db_error(&e))?
        .iter()
        .map(file_from_row)
        .map(|f| (f.path.clone(), f))
        .collect();
    let mut entries: Vec<IndexDirEntry> = groups
        .iter()
        .filter_map(|r| {
            let name: String = r.get(0);
            if name.is_empty() {
                return None;
            }
            let path = format!("{prefix}{name}");
            Some(IndexDirEntry {
                is_dir: r.get::<bool, _>(1),
                size: to_u64(r.get(2)).unwrap_or(0),
                files: to_u64(r.get(3)).unwrap_or(0),
                file: own.get(&path).cloned(),
                name,
                path,
            })
        })
        .collect();
    entries.sort_by(|a, b| (!a.is_dir, &a.name).cmp(&(!b.is_dir, &b.name)));
    Ok(entries)
}

async fn search(
    conn: &mut SqliteConnection,
    pattern: &FilePattern,
    limit: u32,
) -> Result<Vec<IndexFile>, IndexError> {
    let limit = limit as usize;
    match pattern {
        FilePattern::Contains(text) => Ok(sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT {FILE_COLUMNS} FROM files WHERE kind = 'file' \
             AND instr(lower(path), lower(?)) > 0 ORDER BY path LIMIT ?"
        )))
        .bind(text)
        .bind(i64::try_from(limit).unwrap_or(i64::MAX))
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| db_error(&e))?
        .iter()
        .map(file_from_row)
        .collect()),
        FilePattern::Glob(glob) => {
            let filter = PathFilter::new(std::slice::from_ref(glob), &[])
                .map_err(|e| IndexError::Io(e.to_string()))?;
            let mut out = Vec::new();
            let sql = format!(
                "SELECT {FILE_COLUMNS} FROM files WHERE kind = 'file' AND path > ? \
                 ORDER BY path LIMIT ?"
            );
            let mut after = String::new();
            loop {
                let rows = sqlx::query(sqlx::AssertSqlSafe((sql).as_str()))
                    .bind(&after)
                    .bind(PAGE)
                    .fetch_all(&mut *conn)
                    .await
                    .map_err(|e| db_error(&e))?;
                let Some(last) = rows.last() else {
                    return Ok(out);
                };
                after = last.get(0);
                for r in &rows {
                    let path: &str = r.get(0);
                    if filter.matches(path) {
                        out.push(file_from_row(r));
                        if out.len() >= limit {
                            return Ok(out);
                        }
                    }
                }
            }
        }
    }
}

/// The changed files of `main` (a) against `b`, as a CTE.
const DIFF_CTE: &str = "WITH fa AS (SELECT path, size, sha256, mtime FROM main.files \
     WHERE kind = 'file' AND status IN ('stored', 'changed')), \
   fb AS (SELECT path, size, sha256, mtime FROM b.files \
     WHERE kind = 'file' AND status IN ('stored', 'changed')), \
   d AS (SELECT COALESCE(fa.path, fb.path) AS path, fa.size AS size_a, fb.size AS size_b, \
     fa.sha256 AS sha_a, fb.sha256 AS sha_b, fa.mtime AS mtime_a, fb.mtime AS mtime_b, \
     CASE WHEN fa.path IS NULL THEN 'added' WHEN fb.path IS NULL THEN 'removed' \
          WHEN fa.sha256 IS NOT fb.sha256 OR fa.size != fb.size THEN 'modified' END AS change \
     FROM fa FULL OUTER JOIN fb ON fa.path = fb.path) ";

fn parse_change(raw: Option<&str>) -> Option<FileChange> {
    match raw? {
        "added" => Some(FileChange::Added),
        "removed" => Some(FileChange::Removed),
        "modified" => Some(FileChange::Modified),
        _ => None,
    }
}

async fn compare(
    conn: &mut SqliteConnection,
    b: &Path,
    change: Option<FileChange>,
    page: PageRequest,
) -> Result<IndexComparison, IndexError> {
    let e = |e: sqlx::Error| db_error(&e);
    let b_text = b
        .to_str()
        .ok_or_else(|| IndexError::Io(format!("{}: not UTF-8", b.display())))?;
    sqlx::query("ATTACH DATABASE ? AS b")
        .bind(b_text)
        .execute(&mut *conn)
        .await
        .map_err(e)?;
    let result = async {
        let mut out = IndexComparison::default();
        let counts = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{DIFF_CTE} SELECT change, COUNT(*), SUM(COALESCE(size_a, 0)), \
             SUM(COALESCE(size_b, 0)) FROM d GROUP BY change"
        )))
        .fetch_all(&mut *conn)
        .await
        .map_err(e)?;
        for r in &counts {
            let n = to_u64(r.get(1)).unwrap_or(0);
            match parse_change(r.get(0)) {
                Some(FileChange::Added) => {
                    out.added = n;
                    out.added_bytes = to_u64(r.get(3)).unwrap_or(0);
                }
                Some(FileChange::Removed) => {
                    out.removed = n;
                    out.removed_bytes = to_u64(r.get(2)).unwrap_or(0);
                }
                Some(FileChange::Modified) => out.modified = n,
                None => out.unchanged = n,
            }
        }
        out.total = match change {
            Some(FileChange::Added) => out.added,
            Some(FileChange::Removed) => out.removed,
            Some(FileChange::Modified) => out.modified,
            None => out.added + out.removed + out.modified,
        };
        out.files = sqlx::query(sqlx::AssertSqlSafe(format!(
            "{DIFF_CTE} SELECT path, change, size_a, size_b, sha_a, sha_b, mtime_a, mtime_b \
             FROM d WHERE change IS NOT NULL AND (?1 IS NULL OR change = ?1) \
             ORDER BY path LIMIT ?2 OFFSET ?3"
        )))
        .bind(change.map(FileChange::as_str))
        .bind(i64::from(page.page_size))
        .bind(to_i64(page.offset()))
        .fetch_all(&mut *conn)
        .await
        .map_err(e)?
        .iter()
        .filter_map(|r| {
            Some(FileDiff {
                path: r.get(0),
                change: parse_change(r.get(1))?,
                size_a: to_u64(r.get(2)),
                size_b: to_u64(r.get(3)),
                sha256_a: r.get(4),
                sha256_b: r.get(5),
                mtime_a: time(r.get(6)),
                mtime_b: time(r.get(7)),
            })
        })
        .collect();
        out.tables = sqlx::query(
            "WITH ta AS (SELECT name, \"rows\", dump_sha256 FROM main.db_tables), \
                  tb AS (SELECT name, \"rows\", dump_sha256 FROM b.db_tables) \
             SELECT COALESCE(ta.name, tb.name) AS name, ta.\"rows\", tb.\"rows\", \
                    ta.dump_sha256, tb.dump_sha256, ta.name IS NULL, tb.name IS NULL \
             FROM ta FULL OUTER JOIN tb ON ta.name = tb.name ORDER BY name",
        )
        .fetch_all(&mut *conn)
        .await
        .map_err(e)?
        .iter()
        .map(|r| {
            let (rows_a, rows_b) = (to_u64(r.get(1)), to_u64(r.get(2)));
            let (sha_a, sha_b): (Option<String>, Option<String>) = (r.get(3), r.get(4));
            let change = if r.get::<bool, _>(5) {
                Some(FileChange::Added)
            } else if r.get::<bool, _>(6) {
                Some(FileChange::Removed)
            } else if rows_a != rows_b || sha_a != sha_b {
                Some(FileChange::Modified)
            } else {
                None
            };
            TableDiff {
                name: r.get(0),
                change,
                rows_a,
                rows_b,
                dump_sha256_a: sha_a,
                dump_sha256_b: sha_b,
            }
        })
        .collect();
        Ok(out)
    }
    .await;
    let _ = sqlx::query("DETACH DATABASE b").execute(&mut *conn).await;
    result
}

pub(crate) async fn close(conn: SqliteConnection) {
    if let Err(e) = conn.close().await {
        tracing::debug!(error = %e, "index connection not closed cleanly");
    }
}

#[async_trait]
impl VersionIndexReader for SqliteIndexReader {
    async fn has_index(&self, version: &RepositoryPath) -> Result<bool, IndexError> {
        Ok(self.locate(version).await?.is_some())
    }

    async fn report(&self, version: &RepositoryPath) -> Result<Option<IndexReport>, IndexError> {
        let Some(path) = self.locate(version).await? else {
            return Ok(None);
        };
        let mut conn = open(&path).await?;
        let format_version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut conn)
            .await
            .map_err(|e| db_error(&e))?;
        let meta = read_meta(&mut conn).await;
        let tree = tree_stats(&mut conn).await;
        close(conn).await;
        Ok(Some(IndexReport {
            format_version: u32::try_from(format_version).unwrap_or(0),
            meta: meta?,
            tree: tree?,
        }))
    }

    async fn list_dir(
        &self,
        version: &RepositoryPath,
        dir: &str,
        scope: DirScope,
    ) -> Result<Option<Vec<IndexDirEntry>>, IndexError> {
        let Some(path) = self.locate(version).await? else {
            return Ok(None);
        };
        let mut conn = open(&path).await?;
        let listed = list_dir(&mut conn, dir.trim_matches('/'), scope).await;
        close(conn).await;
        listed.map(Some)
    }

    async fn search(
        &self,
        version: &RepositoryPath,
        pattern: &FilePattern,
        limit: u32,
    ) -> Result<Option<Vec<IndexFile>>, IndexError> {
        let Some(path) = self.existing_sidecar(version).await? else {
            return Ok(None);
        };
        let mut conn = open(&path).await?;
        let found = search(&mut conn, pattern, limit).await;
        close(conn).await;
        found.map(Some)
    }

    async fn compare(
        &self,
        a: &RepositoryPath,
        b: &RepositoryPath,
        change: Option<FileChange>,
        page: PageRequest,
    ) -> Result<Option<IndexComparison>, IndexError> {
        let (Some(path_a), Some(path_b)) = (self.locate(a).await?, self.locate(b).await?) else {
            return Ok(None);
        };
        let mut conn = open(&path_a).await?;
        let compared = compare(&mut conn, &path_b, change, page).await;
        close(conn).await;
        compared.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_extracted_index_is_unique_per_destination_and_path() {
        // The same version on two disks (or two folders) does not share its index.
        assert_ne!(
            cache_file_name("local:/Volumes/A/Arka/s/db-x/2026.zip"),
            cache_file_name("local:/Volumes/B/Arka/s/db-x/2026.zip")
        );
        // Neither `a/b` nor `a_b` collide, and the same scope gives the same name.
        assert_ne!(
            cache_file_name("remote:s/a/b/2026.zip"),
            cache_file_name("remote:s/a_b/2026.zip")
        );
        assert_eq!(
            cache_file_name("remote:s/a/b/2026.zip"),
            cache_file_name("remote:s/a/b/2026.zip")
        );
    }

    #[test]
    fn the_cache_drops_temporaries_and_what_nobody_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".x.1.tmp"), b"partial").unwrap();
        let old = dir.path().join("old.sqlite");
        std::fs::write(&old, b"x").unwrap();
        let modified =
            std::time::SystemTime::now() - std::time::Duration::from_secs(MAX_AGE_SECS + 60);
        std::fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let fresh = dir.path().join("fresh.sqlite");
        std::fs::write(&fresh, b"x").unwrap();

        prune_dir(dir.path());

        assert!(!dir.path().join(".x.1.tmp").exists());
        assert!(!old.exists());
        assert!(fresh.exists());
    }
}
