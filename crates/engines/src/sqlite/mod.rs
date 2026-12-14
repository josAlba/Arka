//! SQLite databases as a source (ADR-007, SDD §11.2): a consistent copy of a database file,
//! what it contains and the files a restore writes back.
//!
//! - **Copy**: `VACUUM INTO` from a read-only connection. It runs inside one read
//!   transaction, so it sees a single state of the database even while another process
//!   writes (a WAL database keeps writing; a rollback-journal one waits for the copy), and
//!   writes a compact file with the same page size, `user_version` and `application_id`.
//! - **What it contains** ([`describe`]): tables, views, triggers, rows, the bytes of every
//!   table (with its indexes, from `dbstat`) and a SHA-256 of the rows of each table, in
//!   storage order (the index of the version compares versions with it).
//! - **Restore** ([`check`], [`copy_tables`], [`replace_tables`]): a version is a whole
//!   database file; a restore of some tables builds a new file with them.
//! - Over SFTP ([`remote`]): `sqlite3 <db> ".backup …"` on the server when it can run it,
//!   or the file and its journal downloaded as they are.
//!
//! Everything here is blocking (rusqlite): the async wrappers run it in
//! `spawn_blocking` and interrupt the statement in progress when the token is cancelled.

pub mod remote;

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::types::ValueRef;
use rusqlite::{Connection, InterruptHandle, OpenFlags};
use sha2::{Digest, Sha256};

use crate::common::{CancellationToken, EngineError, Result};

/// The first 16 bytes of every SQLite 3 database.
pub const HEADER: &[u8; 16] = b"SQLite format 3\0";

/// How long a copy waits for a writer that holds the database (rollback-journal mode).
pub const BUSY_TIMEOUT: Duration = Duration::from_secs(30);

/// A table or a view of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteTable {
    pub name: String,
    /// `table` or `view`.
    pub kind: &'static str,
    /// Rows of a table (`None` for a view or a virtual table that cannot be read).
    pub rows: Option<u64>,
    /// Bytes of the table and its indexes in the file (`None` without `dbstat`).
    pub bytes: Option<u64>,
    /// SHA-256 (hex) of the rows of a table, in storage order (`None` if not hashed).
    pub sha256: Option<String>,
    /// `CREATE TABLE …` / `CREATE VIEW …` as stored in the schema.
    pub create_sql: String,
}

/// A trigger or a view (`db_objects` of the index of the version).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteObject {
    /// `view` or `trigger`.
    pub kind: &'static str,
    pub name: String,
    pub sha256: String,
}

/// What a database file contains.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteDescription {
    /// Version of the SQLite library that read it (`3.46.0`).
    pub library_version: String,
    pub page_size: u64,
    pub user_version: i64,
    pub file_bytes: u64,
    pub tables: Vec<SqliteTable>,
    pub objects: Vec<SqliteObject>,
}

impl SqliteDescription {
    /// Rows of every table.
    #[must_use]
    pub fn rows(&self) -> u64 {
        self.tables.iter().filter_map(|t| t.rows).sum()
    }
}

pub(crate) fn sql_err(e: &rusqlite::Error, context: &str) -> EngineError {
    use rusqlite::ErrorCode as C;
    let message = format!("{context}: {e}");
    match e {
        rusqlite::Error::SqliteFailure(f, _) => match f.code {
            C::DatabaseBusy | C::DatabaseLocked => EngineError::Lock(message),
            C::OperationInterrupted => EngineError::Cancelled,
            C::PermissionDenied | C::ReadOnly | C::CannotOpen => {
                EngineError::PermissionDenied(message)
            }
            C::NotADatabase | C::DatabaseCorrupt => EngineError::InvalidInput(message),
            C::DiskFull => EngineError::DiskFull(message),
            _ => EngineError::Io(message),
        },
        _ => EngineError::Io(message),
    }
}

/// `"name"` with the inner quotes doubled.
#[must_use]
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Whether `path` starts with the SQLite header (`false` for a shorter or other file).
pub fn has_header(path: &Path) -> Result<bool> {
    use std::io::Read;
    let mut file = std::fs::File::open(path)
        .map_err(|e| EngineError::from_io(&e, &path.display().to_string()))?;
    let mut buf = [0u8; 16];
    match file.read_exact(&mut buf) {
        Ok(()) => Ok(&buf == HEADER),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(EngineError::from_io(&e, &path.display().to_string())),
    }
}

fn open_read_only(path: &Path) -> Result<Connection> {
    if !path.is_file() {
        return Err(EngineError::NotFound(format!(
            "{} is not a file",
            path.display()
        )));
    }
    // An empty file is an empty database for SQLite; a backup of it is meaningless.
    if !has_header(path)? {
        return Err(EngineError::InvalidInput(format!(
            "{} is not a SQLite 3 database",
            path.display()
        )));
    }
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| sql_err(&e, &path.display().to_string()))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| sql_err(&e, "busy_timeout"))?;
    Ok(conn)
}

fn open_read_write(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| sql_err(&e, &path.display().to_string()))?;
    conn.busy_timeout(BUSY_TIMEOUT)
        .map_err(|e| sql_err(&e, "busy_timeout"))?;
    Ok(conn)
}

/// A consistent, compact copy of `source` in `target` (which must not exist), with
/// `VACUUM INTO` (see the module docs). `source` is never written.
pub fn snapshot(source: &Path, target: &Path) -> Result<()> {
    let conn = open_read_only(source)?;
    vacuum_into(&conn, target)
}

fn vacuum_into(conn: &Connection, target: &Path) -> Result<()> {
    let target_str = target
        .to_str()
        .ok_or_else(|| EngineError::InvalidInput(format!("{} is not UTF-8", target.display())))?;
    conn.execute("VACUUM INTO ?1", [target_str])
        .map_err(|e| sql_err(&e, "VACUUM INTO"))?;
    Ok(())
}

/// Recovers a copy that was downloaded with its journal (`-wal` / `-journal` next to it):
/// opening it read-write applies the WAL or rolls back the interrupted transaction; then
/// [`snapshot`] writes the consistent copy to `target`.
pub fn recover_into(downloaded: &Path, target: &Path) -> Result<()> {
    if !has_header(downloaded)? {
        return Err(EngineError::InvalidInput(format!(
            "{} is not a SQLite 3 database",
            downloaded.display()
        )));
    }
    let conn = open_read_write(downloaded)?;
    // Reading the schema replays the journal; the checkpoint folds a WAL into the file.
    conn.query_row("SELECT count(*) FROM sqlite_schema", [], |r| {
        r.get::<_, i64>(0)
    })
    .map_err(|e| sql_err(&e, "schema"))?;
    let _ = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    vacuum_into(&conn, target)
}

/// `PRAGMA quick_check` and the header: what a restore checks before writing a file.
pub fn check(path: &Path) -> Result<()> {
    let conn = open_read_only(path)?;
    let result: String = conn
        .query_row("PRAGMA quick_check", [], |r| r.get(0))
        .map_err(|e| sql_err(&e, "quick_check"))?;
    if result == "ok" {
        Ok(())
    } else {
        Err(EngineError::CorruptArchive(format!(
            "the database of the version is damaged: {result}"
        )))
    }
}

/// One row of `sqlite_schema` (internal `sqlite_*` objects excluded).
struct SchemaRow {
    kind: String,
    name: String,
    table: String,
    sql: String,
}

fn schema(conn: &Connection, prefix: &str) -> Result<Vec<SchemaRow>> {
    let sql = format!(
        "SELECT type, name, tbl_name, coalesce(sql, '') FROM {prefix}sqlite_schema
         WHERE name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY rowid"
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| sql_err(&e, "schema"))?;
    let rows = stmt
        .query_map([], |r| {
            Ok(SchemaRow {
                kind: r.get(0)?,
                name: r.get(1)?,
                table: r.get(2)?,
                sql: r.get(3)?,
            })
        })
        .map_err(|e| sql_err(&e, "schema"))?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| sql_err(&e, "schema"))
}

fn is_virtual(row: &SchemaRow) -> bool {
    row.sql
        .trim_start()
        .get(..20)
        .is_some_and(|s| s.eq_ignore_ascii_case("CREATE VIRTUAL TABLE"))
}

/// Bytes of every table with its indexes (`dbstat`); empty when the library lacks it.
fn sizes(conn: &Connection, schema: &[SchemaRow]) -> std::collections::HashMap<String, u64> {
    let mut by_object = std::collections::HashMap::new();
    let Ok(mut stmt) = conn.prepare("SELECT name, sum(pgsize) FROM dbstat GROUP BY name") else {
        return by_object;
    };
    let Ok(rows) = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))) else {
        return by_object;
    };
    for (name, bytes) in rows.flatten() {
        by_object.insert(name, u64::try_from(bytes).unwrap_or(0));
    }
    let mut by_table = std::collections::HashMap::new();
    for row in schema {
        if let Some(bytes) = by_object.get(&row.name) {
            *by_table.entry(row.table.clone()).or_insert(0) += *bytes;
        }
    }
    by_table
}

fn hash_value(hasher: &mut Sha256, value: ValueRef<'_>) {
    match value {
        ValueRef::Null => hasher.update([0u8]),
        ValueRef::Integer(i) => {
            hasher.update([1u8]);
            hasher.update(i.to_le_bytes());
        }
        ValueRef::Real(f) => {
            hasher.update([2u8]);
            hasher.update(f.to_bits().to_le_bytes());
        }
        ValueRef::Text(t) => {
            hasher.update([3u8]);
            hasher.update((t.len() as u64).to_le_bytes());
            hasher.update(t);
        }
        ValueRef::Blob(b) => {
            hasher.update([4u8]);
            hasher.update((b.len() as u64).to_le_bytes());
            hasher.update(b);
        }
    }
}

/// Rows and SHA-256 of a table, reading it in storage order (rowid or primary key).
fn table_rows(
    conn: &Connection,
    name: &str,
    hash: bool,
    cancel: &CancellationToken,
) -> Result<(u64, Option<String>)> {
    let ident = quote_ident(name);
    if !hash {
        let rows: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {ident}"), [], |r| r.get(0))
            .map_err(|e| sql_err(&e, name))?;
        return Ok((u64::try_from(rows).unwrap_or(0), None));
    }
    let mut stmt = conn
        .prepare(&format!("SELECT * FROM {ident}"))
        .map_err(|e| sql_err(&e, name))?;
    let columns = stmt.column_count();
    let mut hasher = Sha256::new();
    let mut rows = stmt.query([]).map_err(|e| sql_err(&e, name))?;
    let mut count = 0u64;
    while let Some(row) = rows.next().map_err(|e| sql_err(&e, name))? {
        for i in 0..columns {
            hash_value(&mut hasher, row.get_ref(i).map_err(|e| sql_err(&e, name))?);
        }
        count += 1;
        if count.is_multiple_of(4096) && cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
    }
    Ok((count, Some(hex(&hasher.finalize()))))
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn sha256_text(text: &str) -> String {
    hex(&Sha256::digest(text.as_bytes()))
}

/// What `path` contains (see the module docs). `hash`: also the SHA-256 of the rows of
/// every table (reads the whole database). Only the tables of `only` when given.
pub fn describe(
    path: &Path,
    hash: bool,
    only: Option<&[String]>,
    cancel: &CancellationToken,
) -> Result<SqliteDescription> {
    let conn = open_read_only(path)?;
    describe_conn(&conn, path, hash, only, cancel)
}

fn describe_conn(
    conn: &Connection,
    path: &Path,
    hash: bool,
    only: Option<&[String]>,
    cancel: &CancellationToken,
) -> Result<SqliteDescription> {
    let schema = schema(conn, "")?;
    let sizes = sizes(conn, &schema);
    let pragma = |name: &str| -> Result<i64> {
        conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
            .map_err(|e| sql_err(&e, name))
    };
    let mut tables = Vec::new();
    let mut objects = Vec::new();
    for row in &schema {
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        let wanted = only.is_none_or(|list| list.iter().any(|t| t == &row.table));
        match row.kind.as_str() {
            "table" if wanted => {
                // A virtual table whose module is missing cannot be read: it is listed.
                let read = table_rows(conn, &row.name, hash && !is_virtual(row), cancel);
                let (rows, sha256) = match read {
                    Ok((rows, sha)) => (Some(rows), sha),
                    Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
                    Err(e) if is_virtual(row) => {
                        tracing::debug!(table = %row.name, error = %e, "virtual table not read");
                        (None, None)
                    }
                    Err(e) => return Err(e),
                };
                tables.push(SqliteTable {
                    name: row.name.clone(),
                    kind: "table",
                    rows,
                    bytes: sizes.get(&row.name).copied(),
                    sha256,
                    create_sql: row.sql.clone(),
                });
            }
            "view" if wanted => {
                tables.push(SqliteTable {
                    name: row.name.clone(),
                    kind: "view",
                    rows: None,
                    bytes: None,
                    sha256: Some(sha256_text(&row.sql)),
                    create_sql: row.sql.clone(),
                });
                objects.push(SqliteObject {
                    kind: "view",
                    name: row.name.clone(),
                    sha256: sha256_text(&row.sql),
                });
            }
            "trigger" if wanted => objects.push(SqliteObject {
                kind: "trigger",
                name: row.name.clone(),
                sha256: sha256_text(&row.sql),
            }),
            _ => {}
        }
    }
    let page_size = u64::try_from(pragma("page_size")?).unwrap_or(0);
    let page_count = u64::try_from(pragma("page_count")?).unwrap_or(0);
    let file_bytes = std::fs::metadata(path)
        .map(|m| m.len())
        .unwrap_or(page_size * page_count);
    Ok(SqliteDescription {
        library_version: rusqlite::version().to_owned(),
        page_size,
        user_version: pragma("user_version")?,
        file_bytes,
        tables,
        objects,
    })
}

/// Exact rows of `tables` (missing tables are left out): the validation of a restore.
pub fn count_rows(path: &Path, tables: &[String]) -> Result<Vec<(String, u64)>> {
    let conn = open_read_only(path)?;
    let existing: Vec<String> = schema(&conn, "")?
        .into_iter()
        .filter(|r| r.kind == "table" && !is_virtual(r))
        .map(|r| r.name)
        .collect();
    let mut out = Vec::new();
    for name in tables {
        if !existing.contains(name) {
            continue;
        }
        let rows: i64 = conn
            .query_row(
                &format!("SELECT count(*) FROM {}", quote_ident(name)),
                [],
                |r| r.get(0),
            )
            .map_err(|e| sql_err(&e, name))?;
        out.push((name.clone(), u64::try_from(rows).unwrap_or(0)));
    }
    Ok(out)
}

/// The columns a row can be inserted into (generated columns are computed).
fn insertable_columns(conn: &Connection, schema_name: &str, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT name FROM pragma_table_xinfo(?1, ?2) WHERE hidden = 0 ORDER BY cid")
        .map_err(|e| sql_err(&e, table))?;
    let names = stmt
        .query_map([table, schema_name], |r| r.get::<_, String>(0))
        .map_err(|e| sql_err(&e, table))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| sql_err(&e, table))?;
    Ok(names)
}

/// The schema SQL of a version is untrusted (a shared destination can be manipulated): only
/// the `CREATE` statements SQLite writes for a table, view, index or trigger, without
/// `ATTACH`/`DETACH`, `PRAGMA`, `VACUUM` or a module that is not a normal SQLite one.
fn safe_schema_sql(sql: &str) -> bool {
    let trimmed = sql.trim();
    if trimmed.is_empty() {
        return false;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.starts_with("create ") {
        return false;
    }
    let words = |text: &str| {
        text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|w| !w.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    for bad in ["attach", "detach", "pragma", "vacuum", "load_extension"] {
        if words(&lower).iter().any(|w| w == bad) {
            return false;
        }
    }
    if lower.contains("virtual table")
        && let Some((_, rest)) = lower.split_once(" using ")
    {
        let module = rest
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .find(|w| !w.is_empty())
            .unwrap_or_default();
        if !matches!(module, "fts3" | "fts4" | "fts5" | "rtree" | "dbstat") {
            return false;
        }
    }
    // One statement (a trigger body legitimately has `;` inside `BEGIN … END`).
    let body = trimmed.trim_end_matches(';');
    lower.starts_with("create trigger") || !body.contains(';')
}

/// Copies `tables` (structure, rows, indexes and triggers) from the attached `src` into
/// `main`, dropping them first in `main`. Returns the tables copied.
fn copy_into_main(
    conn: &Connection,
    tables: &[String],
    cancel: &CancellationToken,
) -> Result<Vec<String>> {
    let source = schema(conn, "src.")?;
    let mut copied = Vec::new();
    for name in tables {
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        let Some(table) = source
            .iter()
            .find(|r| &r.name == name && (r.kind == "table" || r.kind == "view"))
        else {
            continue;
        };
        let ident = quote_ident(name);
        let existing: Option<String> = conn
            .query_row(
                "SELECT type FROM main.sqlite_schema WHERE name = ?1",
                [name],
                |r| r.get(0),
            )
            .ok();
        match existing.as_deref() {
            Some("view") => conn.execute_batch(&format!("DROP VIEW main.{ident}")),
            Some(_) => conn.execute_batch(&format!("DROP TABLE main.{ident}")),
            None => Ok(()),
        }
        .map_err(|e| sql_err(&e, name))?;
        if !safe_schema_sql(&table.sql) {
            return Err(EngineError::CorruptArchive(format!(
                "unsafe schema SQL for table {name}"
            )));
        }
        conn.execute_batch(&table.sql)
            .map_err(|e| sql_err(&e, name))?;
        if table.kind == "table" && !is_virtual(table) {
            let columns = insertable_columns(conn, "src", name)?
                .iter()
                .map(|c| quote_ident(c))
                .collect::<Vec<_>>()
                .join(", ");
            conn.execute_batch(&format!(
                "INSERT INTO main.{ident} ({columns}) SELECT {columns} FROM src.{ident}"
            ))
            .map_err(|e| sql_err(&e, name))?;
        }
        for dependent in source
            .iter()
            .filter(|r| &r.table == name && (r.kind == "index" || r.kind == "trigger"))
            .filter(|r| !r.sql.is_empty())
        {
            if !safe_schema_sql(&dependent.sql) {
                return Err(EngineError::CorruptArchive(format!(
                    "unsafe schema SQL for {}",
                    dependent.name
                )));
            }
            conn.execute_batch(&dependent.sql)
                .map_err(|e| sql_err(&e, &dependent.name))?;
        }
        copied.push(name.clone());
    }
    Ok(copied)
}

fn attach(conn: &Connection, from: &Path) -> Result<()> {
    let from = from
        .to_str()
        .ok_or_else(|| EngineError::InvalidInput(format!("{} is not UTF-8", from.display())))?;
    let uri = format!(
        "file:{}?mode=ro",
        from.replace('?', "%3f").replace('#', "%23")
    );
    conn.execute("ATTACH DATABASE ?1 AS src", [uri])
        .map_err(|e| sql_err(&e, "ATTACH"))?;
    Ok(())
}

fn open_uri(path: &Path) -> Result<Connection> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_URI
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| sql_err(&e, &path.display().to_string()))?;
    Ok(conn)
}

/// A new database `to` with only `tables` of `from` (and the `user_version` and page size of
/// `from`). Returns the tables written.
pub fn copy_tables(
    from: &Path,
    to: &Path,
    tables: &[String],
    cancel: &CancellationToken,
) -> Result<Vec<String>> {
    if to.exists() {
        return Err(EngineError::AlreadyExists(to.display().to_string()));
    }
    let header = open_read_only(from)?;
    let page_size: i64 = header
        .query_row("PRAGMA page_size", [], |r| r.get(0))
        .map_err(|e| sql_err(&e, "page_size"))?;
    let user_version: i64 = header
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| sql_err(&e, "user_version"))?;
    drop(header);
    let conn = open_uri(to)?;
    conn.execute_batch(&format!("PRAGMA page_size = {page_size}"))
        .map_err(|e| sql_err(&e, "page_size"))?;
    attach(&conn, from)?;
    conn.execute_batch("PRAGMA foreign_keys = OFF; BEGIN")
        .map_err(|e| sql_err(&e, "BEGIN"))?;
    let copied = match copy_into_main(&conn, tables, cancel) {
        Ok(copied) => copied,
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            drop(conn);
            let _ = std::fs::remove_file(to);
            return Err(e);
        }
    };
    conn.execute_batch(&format!("PRAGMA user_version = {user_version}; COMMIT"))
        .map_err(|e| sql_err(&e, "COMMIT"))?;
    conn.execute_batch("DETACH DATABASE src")
        .map_err(|e| sql_err(&e, "DETACH"))?;
    Ok(copied)
}

/// Replaces `tables` of `target` (a working copy) with those of `from`, in one
/// transaction. Returns the tables written.
pub fn replace_tables(
    target: &Path,
    from: &Path,
    tables: &[String],
    cancel: &CancellationToken,
) -> Result<Vec<String>> {
    // The working copy has no journal of its own: it is a fresh copy of the target.
    let conn = open_uri(target)?;
    attach(&conn, from)?;
    conn.execute_batch("PRAGMA foreign_keys = OFF; BEGIN")
        .map_err(|e| sql_err(&e, "BEGIN"))?;
    match copy_into_main(&conn, tables, cancel) {
        Ok(copied) => {
            conn.execute_batch("COMMIT")
                .map_err(|e| sql_err(&e, "COMMIT"))?;
            conn.execute_batch("DETACH DATABASE src")
                .map_err(|e| sql_err(&e, "DETACH"))?;
            Ok(copied)
        }
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK");
            Err(e)
        }
    }
}

/// The journal files of a database that sit next to it: a restore that replaces the file
/// removes them first (a stale WAL would be replayed over the new database).
#[must_use]
pub fn journal_paths(db: &str) -> [String; 3] {
    [
        format!("{db}-wal"),
        format!("{db}-shm"),
        format!("{db}-journal"),
    ]
}

// --- Structure (the data explorer opens a SQLite version as it is) ---------------------------

/// A column of a table (`PRAGMA table_xinfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteColumn {
    pub name: String,
    /// The declared type (`INTEGER`, `varchar(20)`, `""` without one).
    pub decl_type: String,
    pub not_null: bool,
    /// Position in the primary key (0: not part of it).
    pub pk: u32,
    /// A generated column (virtual or stored).
    pub generated: bool,
}

/// An index of a table (`PRAGMA index_list` / `index_info`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteIndex {
    pub name: String,
    pub unique: bool,
    /// Columns in order (an expression is `""`).
    pub columns: Vec<String>,
    /// `c` (CREATE INDEX), `u` (UNIQUE constraint) or `pk`.
    pub origin: String,
}

/// A table with its columns and indexes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SqliteTableDetail {
    pub name: String,
    pub columns: Vec<SqliteColumn>,
    pub indexes: Vec<SqliteIndex>,
    pub rows: Option<u64>,
    pub create_sql: String,
}

/// The structure of a database: its tables, and the views, triggers and indexes as SQL.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SqliteSchemaDetail {
    pub tables: Vec<SqliteTableDetail>,
    /// `(kind, name, sql)` of the views and triggers.
    pub others: Vec<(String, String, String)>,
}

fn columns_of(conn: &Connection, table: &str) -> Result<Vec<SqliteColumn>> {
    let mut stmt = conn
        .prepare(
            "SELECT name, type, \"notnull\", pk, hidden FROM pragma_table_xinfo(?1) ORDER BY cid",
        )
        .map_err(|e| sql_err(&e, table))?;
    let rows = stmt
        .query_map([table], |r| {
            Ok(SqliteColumn {
                name: r.get(0)?,
                decl_type: r.get::<_, Option<String>>(1)?.unwrap_or_default(),
                not_null: r.get::<_, i64>(2)? != 0,
                pk: u32::try_from(r.get::<_, i64>(3)?).unwrap_or(0),
                generated: r.get::<_, i64>(4)? >= 2,
            })
        })
        .map_err(|e| sql_err(&e, table))?;
    rows.collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| sql_err(&e, table))
}

fn indexes_of(conn: &Connection, table: &str) -> Result<Vec<SqliteIndex>> {
    let mut list = conn
        .prepare("SELECT name, \"unique\", origin FROM pragma_index_list(?1) ORDER BY seq")
        .map_err(|e| sql_err(&e, table))?;
    let items = list
        .query_map([table], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)? != 0,
                r.get::<_, String>(2)?,
            ))
        })
        .map_err(|e| sql_err(&e, table))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(|e| sql_err(&e, table))?;
    let mut out = Vec::new();
    for (name, unique, origin) in items {
        let mut info = conn
            .prepare("SELECT coalesce(name, '') FROM pragma_index_info(?1) ORDER BY seqno")
            .map_err(|e| sql_err(&e, &name))?;
        let columns = info
            .query_map([&name], |r| r.get::<_, String>(0))
            .map_err(|e| sql_err(&e, &name))?
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| sql_err(&e, &name))?;
        out.push(SqliteIndex {
            name,
            unique,
            columns,
            origin,
        });
    }
    Ok(out)
}

/// The structure of `path` (read-only), with the rows of every table.
pub fn schema_details(path: &Path, cancel: &CancellationToken) -> Result<SqliteSchemaDetail> {
    let conn = open_read_only(path)?;
    let mut detail = SqliteSchemaDetail::default();
    for row in schema(&conn, "")? {
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        match row.kind.as_str() {
            "table" => {
                let rows = table_rows(&conn, &row.name, false, cancel)
                    .ok()
                    .map(|(n, _)| n);
                detail.tables.push(SqliteTableDetail {
                    columns: columns_of(&conn, &row.name)?,
                    indexes: indexes_of(&conn, &row.name).unwrap_or_default(),
                    rows,
                    create_sql: row.sql,
                    name: row.name,
                });
            }
            "view" | "trigger" => detail.others.push((row.kind, row.name, row.sql)),
            _ => {}
        }
    }
    Ok(detail)
}

// --- Async wrappers ------------------------------------------------------------------------

/// Runs `work` in a blocking thread. When `cancel` fires, the statement in progress of the
/// connection `work` registers is interrupted and the result is `Cancelled`.
pub async fn blocking<T, F>(cancel: &CancellationToken, work: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&Interrupts, &CancellationToken) -> Result<T> + Send + 'static,
{
    let interrupts = Interrupts::default();
    let task_interrupts = interrupts.clone();
    let token = cancel.clone();
    let mut task = tokio::task::spawn_blocking(move || work(&task_interrupts, &token));
    tokio::select! {
        joined = &mut task => joined.map_err(|e| EngineError::Internal(format!("sqlite task: {e}")))?,
        () = cancel.cancelled() => {
            interrupts.interrupt();
            let _ = task.await;
            Err(EngineError::Cancelled)
        }
    }
}

/// The interrupt handles of the connections a blocking job opened.
#[derive(Clone, Default)]
pub struct Interrupts(std::sync::Arc<std::sync::Mutex<Vec<InterruptHandle>>>);

impl std::fmt::Debug for Interrupts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Interrupts").finish_non_exhaustive()
    }
}

impl Interrupts {
    fn register(&self, conn: &Connection) {
        if let Ok(mut handles) = self.0.lock() {
            handles.push(conn.get_interrupt_handle());
        }
    }

    fn interrupt(&self) {
        if let Ok(handles) = self.0.lock() {
            for handle in handles.iter() {
                handle.interrupt();
            }
        }
    }
}

/// [`snapshot`], interruptible.
pub async fn snapshot_async(
    source: PathBuf,
    target: PathBuf,
    cancel: &CancellationToken,
) -> Result<()> {
    blocking(cancel, move |interrupts, _| {
        let conn = open_read_only(&source)?;
        interrupts.register(&conn);
        vacuum_into(&conn, &target)
    })
    .await
}

/// [`recover_into`], interruptible.
pub async fn recover_async(
    downloaded: PathBuf,
    target: PathBuf,
    cancel: &CancellationToken,
) -> Result<()> {
    blocking(cancel, move |_, _| recover_into(&downloaded, &target)).await
}

/// [`describe`], interruptible.
pub async fn describe_async(
    path: PathBuf,
    hash: bool,
    only: Option<Vec<String>>,
    cancel: &CancellationToken,
) -> Result<SqliteDescription> {
    blocking(cancel, move |interrupts, token| {
        let conn = open_read_only(&path)?;
        interrupts.register(&conn);
        describe_conn(&conn, &path, hash, only.as_deref(), token)
    })
    .await
}

/// [`schema_details`], in a blocking thread.
pub async fn schema_details_async(
    path: PathBuf,
    cancel: &CancellationToken,
) -> Result<SqliteSchemaDetail> {
    blocking(cancel, move |_, token| schema_details(&path, token)).await
}

/// [`count_rows`], in a blocking thread.
pub async fn count_rows_async(path: PathBuf, tables: Vec<String>) -> Result<Vec<(String, u64)>> {
    blocking(&CancellationToken::new(), move |_, _| {
        count_rows(&path, &tables)
    })
    .await
}

/// [`check`], in a blocking thread.
pub async fn check_async(path: PathBuf) -> Result<()> {
    blocking(&CancellationToken::new(), move |_, _| check(&path)).await
}

#[cfg(test)]
mod tests;
