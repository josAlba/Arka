//! Version trees (ADR-013, format §7): the index of a deduplicated version is this same
//! index in **format 3** (the schema of `arka_dedup::tree`, which extends [`super::SCHEMA`])
//! with the chunks of every file. It is written with the writer of the index (so the
//! report, the search and the comparison read it like any index) and sealed with zstd by
//! `arka-dedup`.

use std::path::Path;

use arka_application::ports::{IndexError, IndexFile, IndexMeta};
use arka_dedup::tree::{APPLICATION_ID, TreeDedup, USER_VERSION};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection, QueryBuilder, Sqlite, SqliteConnection};

use super::writer::write_meta;
use super::{db_error, io_error, secs, to_i64};

/// Rows per `INSERT` (23 columns).
const ROWS_PER_INSERT: usize = 200;

/// The columns of a file row that only a tree has.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct TreeColumns {
    /// The ids of its chunks, concatenated (`None`: folders, links, files not stored).
    pub chunks: Option<Vec<u8>>,
    pub inode: Option<i64>,
    pub dev: Option<i64>,
    /// Taken from the previous tree without reading the file.
    pub reused: bool,
    /// Nanoseconds of `mtime` and `ctime` (local sources, ADR-013 §9).
    pub mtime_nsec: Option<i64>,
    pub ctime_nsec: Option<i64>,
}

/// Creates an empty tree at `path` (a file of the staging area; replaced if it exists).
pub(crate) async fn create_tree(path: &Path) -> Result<SqliteConnection, IndexError> {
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
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA application_id = {APPLICATION_ID}"
    )))
    .execute(&mut conn)
    .await
    .map_err(|e| db_error(&e))?;
    for statement in arka_dedup::tree::SCHEMA
        .split(';')
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        sqlx::query(statement)
            .execute(&mut conn)
            .await
            .map_err(|e| db_error(&e))?;
    }
    Ok(conn)
}

/// Appends rows of `files`.
pub(crate) async fn insert_tree_files(
    conn: &mut SqliteConnection,
    rows: &[(IndexFile, TreeColumns)],
) -> Result<(), IndexError> {
    let mut tx = conn.begin().await.map_err(|e| db_error(&e))?;
    for chunk in rows.chunks(ROWS_PER_INSERT) {
        let mut q: QueryBuilder<Sqlite> = QueryBuilder::new(
            "INSERT OR REPLACE INTO files (path, kind, size, mode, uid, gid, owner, group_name, \
             mtime, ctime, btime, atime, symlink_target, sha256, crc32, zip_entry, stored_size, \
             status, note, chunks, inode, dev, reused, mtime_nsec, ctime_nsec) ",
        );
        q.push_values(chunk, |mut b, (f, t)| {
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
                .push_bind(None::<i64>)
                .push_bind(None::<&str>)
                .push_bind(None::<i64>)
                .push_bind(f.status.as_str())
                .push_bind(f.note.as_deref())
                .push_bind(t.chunks.as_deref())
                .push_bind(t.inode)
                .push_bind(t.dev)
                .push_bind(i64::from(t.reused))
                .push_bind(t.mtime_nsec)
                .push_bind(t.ctime_nsec);
        });
        q.build()
            .execute(&mut *tx)
            .await
            .map_err(|e| db_error(&e))?;
    }
    tx.commit().await.map_err(|e| db_error(&e))
}

/// Writes every table but `files`, the `dedup` row and the format (3), and closes the tree.
pub(crate) async fn finish_tree(
    mut conn: SqliteConnection,
    meta: IndexMeta,
    dedup: &TreeDedup,
) -> Result<(), IndexError> {
    write_meta(&mut conn, meta).await?;
    sqlx::query(
        "INSERT INTO dedup (repo_id, key_id, parent_version, chunker, chunks_total, chunks_new, \
         logical_bytes, new_raw_bytes, new_stored_bytes, files_read, files_reused) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&dedup.repo_id)
    .bind(&dedup.key_id)
    .bind(dedup.parent_version.as_deref())
    .bind(&dedup.chunker)
    .bind(dedup.chunks_total)
    .bind(dedup.chunks_new)
    .bind(dedup.logical_bytes)
    .bind(dedup.new_raw_bytes)
    .bind(dedup.new_stored_bytes)
    .bind(dedup.files_read)
    .bind(dedup.files_reused)
    .execute(&mut conn)
    .await
    .map_err(|e| db_error(&e))?;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "PRAGMA user_version = {USER_VERSION}"
    )))
    .execute(&mut conn)
    .await
    .map_err(|e| db_error(&e))?;
    conn.close().await.map_err(|e| db_error(&e))
}

/// The `dedup` row of an open tree (`None` in an index that is not a tree).
pub(crate) async fn read_dedup(
    conn: &mut SqliteConnection,
) -> Result<Option<TreeDedup>, IndexError> {
    use sqlx::Row;
    let format: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| db_error(&e))?;
    if format < USER_VERSION {
        return Ok(None);
    }
    let row = sqlx::query(
        "SELECT repo_id, key_id, parent_version, chunker, chunks_total, chunks_new, \
         logical_bytes, new_raw_bytes, new_stored_bytes, files_read, files_reused \
         FROM dedup LIMIT 1",
    )
    .fetch_optional(&mut *conn)
    .await
    .map_err(|e| db_error(&e))?;
    Ok(row.map(|r| TreeDedup {
        repo_id: r.get(0),
        key_id: r.get(1),
        parent_version: r.get(2),
        chunker: r.get(3),
        chunks_total: r.get(4),
        chunks_new: r.get(5),
        logical_bytes: r.get(6),
        new_raw_bytes: r.get(7),
        new_stored_bytes: r.get(8),
        files_read: r.get(9),
        files_reused: r.get(10),
    }))
}

/// `files` and `dirs` stored in an open index or tree.
pub(crate) async fn file_counts(conn: &mut SqliteConnection) -> (u64, u64) {
    use sqlx::Row;
    let counts = sqlx::query(
        "SELECT COALESCE(SUM(kind = 'file' AND status IN ('stored', 'changed')), 0), \
         COALESCE(SUM(kind = 'dir'), 0) FROM files",
    )
    .fetch_one(&mut *conn)
    .await
    .ok();
    let (files, dirs) = counts.map_or((0, 0), |r| (r.get::<i64, _>(0), r.get::<i64, _>(1)));
    (
        u64::try_from(files).unwrap_or(0),
        u64::try_from(dirs).unwrap_or(0),
    )
}
