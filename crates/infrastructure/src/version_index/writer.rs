//! [`VersionIndexWriter`] over SQLite: one connection per index (its own worker thread), no
//! journal (the file is rebuilt if anything fails) and multi-row inserts in transactions.

use std::path::{Path, PathBuf};

use arka_application::ports::{
    INDEX_FORMAT_VERSION, IndexError, IndexFile, IndexMeta, VersionIndexSink, VersionIndexWriter,
};
use async_trait::async_trait;
use futures::io::AsyncRead;
use sha2::{Digest, Sha256};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection, QueryBuilder, Sqlite, SqliteConnection};

use super::{SCHEMA, db_error, io_error, secs, to_i64};

/// Rows per `INSERT` (19 columns: far below the variable limit of SQLite).
const ROWS_PER_INSERT: usize = 200;

/// The [`VersionIndexWriter`] of the app.
#[derive(Debug, Clone, Copy, Default)]
pub struct SqliteIndexWriter;

impl SqliteIndexWriter {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

struct SqliteIndexSink {
    conn: SqliteConnection,
    path: PathBuf,
}

/// Creates an empty index at `path` (any previous file is replaced).
pub(crate) async fn create_index(path: &Path) -> Result<SqliteConnection, IndexError> {
    match tokio::fs::remove_file(path).await {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error(&e, path)),
    }
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Off)
        .synchronous(SqliteSynchronous::Off)
        .pragma("page_size", "4096")
        .pragma("temp_store", "MEMORY");
    let mut conn = SqliteConnection::connect_with(&options)
        .await
        .map_err(|e| db_error(&e))?;
    for statement in SCHEMA.split(';').map(str::trim).filter(|s| !s.is_empty()) {
        sqlx::query(statement)
            .execute(&mut conn)
            .await
            .map_err(|e| db_error(&e))?;
    }
    Ok(conn)
}

#[async_trait]
impl VersionIndexWriter for SqliteIndexWriter {
    async fn create(&self, path: &Path) -> Result<Box<dyn VersionIndexSink>, IndexError> {
        let conn = create_index(path).await?;
        Ok(Box::new(SqliteIndexSink {
            conn,
            path: path.to_owned(),
        }))
    }

    async fn open(&self, path: &Path) -> Result<Box<dyn AsyncRead + Unpin + Send>, IndexError> {
        let file = tokio::fs::File::open(path)
            .await
            .map_err(|e| io_error(&e, path))?;
        Ok(Box::new(crate::connectors::compat::TokioRead(file)))
    }
}

pub(crate) async fn insert_files(
    conn: &mut SqliteConnection,
    files: &[IndexFile],
) -> Result<(), IndexError> {
    let mut tx = conn.begin().await.map_err(|e| db_error(&e))?;
    for chunk in files.chunks(ROWS_PER_INSERT) {
        let mut q: QueryBuilder<Sqlite> = QueryBuilder::new(
            "INSERT OR REPLACE INTO files (path, kind, size, mode, uid, gid, owner, group_name, \
             mtime, ctime, btime, atime, symlink_target, sha256, crc32, zip_entry, stored_size, \
             status, note) ",
        );
        q.push_values(chunk, |mut b, f| {
            b.push_bind(f.path.as_str())
                .push_bind(f.kind.as_str())
                .push_bind(to_i64(f.size))
                .push_bind(f.mode.map(i64::from))
                .push_bind(f.uid.map(i64::from))
                .push_bind(f.gid.map(i64::from))
                .push_bind(f.owner.as_deref())
                .push_bind(f.group_name.as_deref())
                .push_bind(secs(f.mtime))
                .push_bind(secs(f.ctime))
                .push_bind(secs(f.btime))
                .push_bind(secs(f.atime))
                .push_bind(f.symlink_target.as_deref())
                .push_bind(f.sha256.as_deref())
                .push_bind(f.crc32.map(i64::from))
                .push_bind(f.zip_entry.as_deref())
                .push_bind(f.stored_size.map(to_i64))
                .push_bind(f.status.as_str())
                .push_bind(f.note.as_deref());
        });
        q.build()
            .execute(&mut *tx)
            .await
            .map_err(|e| db_error(&e))?;
    }
    tx.commit().await.map_err(|e| db_error(&e))
}

/// SHA-256 of the content of a files version: of `path\0sha256\n` of every file in the zip,
/// by path (the same tree with the same contents gives the same fingerprint).
async fn content_sha256(conn: &mut SqliteConnection) -> Result<Option<String>, IndexError> {
    let mut hasher = Sha256::new();
    let mut any = false;
    let mut after = String::new();
    loop {
        let rows = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT path, sha256 FROM files WHERE kind = 'file' \
             AND status IN ('stored', 'changed') AND path > ? ORDER BY path LIMIT 5000",
        )
        .bind(&after)
        .fetch_all(&mut *conn)
        .await
        .map_err(|e| db_error(&e))?;
        let Some((last, _)) = rows.last() else {
            break;
        };
        after.clone_from(last);
        for (path, sha) in rows {
            any = true;
            hasher.update(path.as_bytes());
            hasher.update([0]);
            hasher.update(sha.unwrap_or_default().as_bytes());
            hasher.update(b"\n");
        }
    }
    Ok(any.then(|| {
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }))
}

/// Writes every table but `files` and sets `user_version`.
pub(crate) async fn write_meta(
    conn: &mut SqliteConnection,
    mut meta: IndexMeta,
) -> Result<(), IndexError> {
    if meta.backup.sha256_of_content.is_none() {
        meta.backup.sha256_of_content = content_sha256(conn).await?;
    }
    let mut tx = conn.begin().await.map_err(|e| db_error(&e))?;
    let e = |e: sqlx::Error| db_error(&e);
    let b = &meta.backup;
    sqlx::query(
        "INSERT INTO backup (version_id, run_id, created_at, finished_at, kind, \"trigger\", \
         app_version, format_version, compression, encryption, original_bytes, stored_bytes, \
         sha256_of_content, warnings, ignored_files, ignored_bytes, ignored_dirs) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&b.version_id)
    .bind(&b.run_id)
    .bind(secs(b.created_at))
    .bind(secs(b.finished_at))
    .bind(&b.kind)
    .bind(&b.trigger)
    .bind(&b.app_version)
    .bind(i64::from(b.format_version))
    .bind(&b.compression)
    .bind(b.encryption.as_deref())
    .bind(to_i64(b.original_bytes))
    .bind(b.stored_bytes.map(to_i64))
    .bind(b.sha256_of_content.as_deref())
    .bind(i64::from(b.warnings))
    .bind(to_i64(b.ignored_files))
    .bind(to_i64(b.ignored_bytes))
    .bind(to_i64(b.ignored_dirs))
    .execute(&mut *tx)
    .await
    .map_err(e)?;
    let h = &meta.host;
    sqlx::query("INSERT INTO host (name, os, os_version, model) VALUES (?, ?, ?, ?)")
        .bind(&h.name)
        .bind(&h.os)
        .bind(h.os_version.as_deref())
        .bind(h.model.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(e)?;
    let s = &meta.server;
    sqlx::query(
        "INSERT INTO server (id, name, host, group_name, access_kind, server_version, latency_ms) \
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&s.id)
    .bind(&s.name)
    .bind(&s.host)
    .bind(s.group_name.as_deref())
    .bind(&s.access_kind)
    .bind(s.server_version.as_deref())
    .bind(s.latency_ms.map(i64::from))
    .execute(&mut *tx)
    .await
    .map_err(e)?;
    let p = &meta.plan;
    sqlx::query(
        "INSERT INTO plan_snapshot (id, name, source_json, schedule_json, retention_json, \
         options_json) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(&p.id)
    .bind(&p.name)
    .bind(&p.source_json)
    .bind(p.schedule_json.as_deref())
    .bind(&p.retention_json)
    .bind(&p.options_json)
    .execute(&mut *tx)
    .await
    .map_err(e)?;
    for ph in &meta.phases {
        sqlx::query(
            "INSERT INTO phases (phase, attempt, started_at, finished_at, bytes, items, outcome) \
             VALUES (?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(&ph.phase)
        .bind(i64::from(ph.attempt))
        .bind(ph.started_at.timestamp())
        .bind(secs(ph.finished_at))
        .bind(to_i64(ph.bytes))
        .bind(to_i64(ph.items))
        .bind(ph.outcome.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(e)?;
    }
    for t in &meta.tables {
        sqlx::query(
            "INSERT INTO db_tables (\"schema\", name, kind, engine, collation, \"rows\", \
             data_bytes, index_bytes, dump_bytes, dump_sha256, create_sql) \
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        )
        .bind(t.schema.as_deref())
        .bind(&t.name)
        .bind(&t.kind)
        .bind(t.engine.as_deref())
        .bind(t.collation.as_deref())
        .bind(t.rows.map(to_i64))
        .bind(t.data_bytes.map(to_i64))
        .bind(t.index_bytes.map(to_i64))
        .bind(t.dump_bytes.map(to_i64))
        .bind(t.dump_sha256.as_deref())
        .bind(t.create_sql.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(e)?;
    }
    for o in &meta.objects {
        sqlx::query(
            "INSERT INTO db_objects (kind, name, definition_sha256, definer) VALUES (?, ?, ?, ?)",
        )
        .bind(&o.kind)
        .bind(&o.name)
        .bind(o.definition_sha256.as_deref())
        .bind(o.definer.as_deref())
        .execute(&mut *tx)
        .await
        .map_err(e)?;
    }
    for w in &meta.warnings {
        sqlx::query("INSERT INTO warnings (at, code, path, message) VALUES (?, ?, ?, ?)")
            .bind(w.at.timestamp())
            .bind(&w.code)
            .bind(w.path.as_deref())
            .bind(&w.message)
            .execute(&mut *tx)
            .await
            .map_err(e)?;
    }
    for f in &meta.ignore_files {
        sqlx::query("INSERT INTO ignore_files (path, sha256, rules) VALUES (?, ?, ?)")
            .bind(&f.path)
            .bind(f.sha256.as_deref())
            .bind(&f.rules)
            .execute(&mut *tx)
            .await
            .map_err(e)?;
    }
    for l in &meta.log {
        sqlx::query("INSERT INTO log (at, level, message) VALUES (?, ?, ?)")
            .bind(l.at.timestamp())
            .bind(&l.level)
            .bind(&l.message)
            .execute(&mut *tx)
            .await
            .map_err(e)?;
    }
    tx.commit().await.map_err(e)?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {INDEX_FORMAT_VERSION}"
    )))
    .execute(&mut *conn)
    .await
    .map_err(|e| db_error(&e))?;
    Ok(())
}

/// Fills `files.stored_size` for the rows already inserted, in batches (the index is
/// written while the zip is built, before the archiver knows the compressed size of the
/// last closed entry; issue #57).
pub(crate) async fn update_stored_sizes(
    conn: &mut SqliteConnection,
    sizes: &[(String, u64)],
) -> Result<(), IndexError> {
    if sizes.is_empty() {
        return Ok(());
    }
    let mut tx = conn.begin().await.map_err(|e| db_error(&e))?;
    sqlx::query(
        "CREATE TEMP TABLE IF NOT EXISTS _stored_sizes (zip_entry TEXT PRIMARY KEY, size INTEGER)",
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| db_error(&e))?;
    sqlx::query("DELETE FROM _stored_sizes")
        .execute(&mut *tx)
        .await
        .map_err(|e| db_error(&e))?;
    for chunk in sizes.chunks(ROWS_PER_INSERT) {
        let mut q: QueryBuilder<Sqlite> =
            QueryBuilder::new("INSERT OR REPLACE INTO _stored_sizes (zip_entry, size) ");
        q.push_values(chunk, |mut b, (name, size)| {
            b.push_bind(name.as_str()).push_bind(to_i64(*size));
        });
        q.build()
            .execute(&mut *tx)
            .await
            .map_err(|e| db_error(&e))?;
    }
    sqlx::query(
        "UPDATE files SET stored_size = \
         (SELECT size FROM _stored_sizes WHERE zip_entry = files.zip_entry) \
         WHERE zip_entry IN (SELECT zip_entry FROM _stored_sizes)",
    )
    .execute(&mut *tx)
    .await
    .map_err(|e| db_error(&e))?;
    tx.commit().await.map_err(|e| db_error(&e))
}

#[async_trait]
impl VersionIndexSink for SqliteIndexSink {
    async fn add_files(&mut self, files: Vec<IndexFile>) -> Result<(), IndexError> {
        insert_files(&mut self.conn, &files).await
    }

    async fn set_stored_sizes(&mut self, sizes: &[(String, u64)]) -> Result<(), IndexError> {
        update_stored_sizes(&mut self.conn, sizes).await
    }

    async fn finish(mut self: Box<Self>, meta: IndexMeta) -> Result<u64, IndexError> {
        write_meta(&mut self.conn, meta).await?;
        let Self { conn, path } = *self;
        conn.close().await.map_err(|e| db_error(&e))?;
        let size = tokio::fs::metadata(&path)
            .await
            .map_err(|e| io_error(&e, &path))?
            .len();
        Ok(size)
    }
}
