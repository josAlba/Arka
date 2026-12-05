//! `SqlSandbox` over rusqlite: the temporary database of an explorer, **always read-only**.
//!
//! - Opened with `SQLITE_OPEN_READ_ONLY` and `PRAGMA query_only = ON`: no statement can
//!   change it, whatever the user types.
//! - Only one statement per run, and only reading ones: `SELECT`, `WITH`, `VALUES`,
//!   `EXPLAIN` and informational `PRAGMA`s. Anything else (`INSERT`, `DROP`, `ATTACH`,
//!   `VACUUM INTO`…) comes back as [`QueryOutcome::ReadOnly`] without running.
//! - A progress handler interrupts a statement past its time limit or when "Detener"
//!   trips its token; the row limit cuts the result.
//! - Every call runs on a blocking thread with its own connection.

use std::path::{Path, PathBuf};
use std::time::Instant;

use arka_application::ports::{
    BrowseTableRequest, ColumnFilter, ConnectorError, ConnectorErrorKind, FilterOp, QueryLimits,
    QueryOutcome, QueryResult, RowPage, SandboxColumn, SandboxRow, SandboxTable, SortKey, SqlCell,
    SqlSandbox, SqlValue,
};
use arka_engines::dump_to_sqlite::quote;
use async_trait::async_trait;
use rusqlite::types::{Value, ValueRef};
use rusqlite::{Connection, OpenFlags, params_from_iter};

/// Bytes of the head of a BLOB in a cell.
pub const BLOB_HEAD: usize = 64;
/// SQLite virtual machine steps between checks of the time limit and the stop button.
const PROGRESS_STEPS: i32 = 1_000;

/// The message of a write, for the user.
pub const READ_ONLY_MESSAGE: &str = "La copia temporal es de solo lectura: solo se pueden ejecutar consultas (SELECT, WITH, EXPLAIN y PRAGMA informativos)";

/// Pragmas that only read.
const READ_PRAGMAS: &[&str] = &[
    "table_info",
    "table_xinfo",
    "table_list",
    "index_list",
    "index_info",
    "index_xinfo",
    "foreign_key_list",
    "database_list",
    "collation_list",
    "function_list",
    "pragma_list",
    "compile_options",
    "page_count",
    "page_size",
    "freelist_count",
    "encoding",
    "user_version",
    "schema_version",
    "integrity_check",
    "quick_check",
];

#[derive(Debug, Clone, Copy, Default)]
pub struct SqliteSandbox;

impl SqliteSandbox {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

fn internal(e: impl std::fmt::Display) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::Internal, e.to_string())
}

fn sqlite_err(e: &rusqlite::Error) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::Protocol, e.to_string())
}

/// A read-only connection.
fn open(db: &Path) -> Result<Connection, ConnectorError> {
    if !db.exists() {
        return Err(ConnectorError::new(
            ConnectorErrorKind::NotFound,
            "the temporary database no longer exists",
        ));
    }
    let conn = Connection::open_with_flags(
        db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| sqlite_err(&e))?;
    conn.execute_batch("PRAGMA query_only = ON; PRAGMA trusted_schema = OFF;")
        .map_err(|e| sqlite_err(&e))?;
    Ok(conn)
}

async fn blocking<T, F>(f: F) -> Result<T, ConnectorError>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, ConnectorError> + Send + 'static,
{
    tokio::task::spawn_blocking(f).await.map_err(internal)?
}

/// Cuts a value to the cell limit.
fn cell(value: ValueRef<'_>, limit: usize) -> SqlCell {
    match value {
        ValueRef::Null => SqlCell::Null,
        ValueRef::Integer(i) => SqlCell::Integer(i),
        ValueRef::Real(r) => SqlCell::Real(r),
        ValueRef::Text(t) => {
            let text = String::from_utf8_lossy(t);
            if limit == usize::MAX || text.len() <= limit {
                return SqlCell::Text {
                    value: text.into_owned(),
                    full_chars: None,
                };
            }
            let total = text.chars().count();
            if total <= limit {
                SqlCell::Text {
                    value: text.into_owned(),
                    full_chars: None,
                }
            } else {
                SqlCell::Text {
                    value: text.chars().take(limit).collect(),
                    full_chars: Some(total as u64),
                }
            }
        }
        ValueRef::Blob(b) => SqlCell::Blob {
            head: if limit == usize::MAX {
                b.to_vec()
            } else {
                b[..b.len().min(BLOB_HEAD)].to_vec()
            },
            size: b.len() as u64,
        },
    }
}

/// The first keyword of a statement, after comments.
fn first_keyword(sql: &str) -> String {
    let mut rest = sql.trim_start();
    loop {
        if let Some(r) = rest.strip_prefix("--") {
            rest = r.split_once('\n').map_or("", |(_, r)| r).trim_start();
        } else if let Some(r) = rest.strip_prefix("/*") {
            rest = r.split_once("*/").map_or("", |(_, r)| r).trim_start();
        } else {
            break;
        }
    }
    rest.chars()
        .take_while(|c| c.is_ascii_alphabetic() || *c == '_')
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Whether `sql` has something after its first statement (`SELECT 1; SELECT 2`).
fn several_statements(sql: &str) -> bool {
    let b = sql.as_bytes();
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < b.len() {
        let c = b[i];
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else if c == b'\'' || c == b'"' || c == b'`' || c == b'[' {
            quote = Some(if c == b'[' { b']' } else { c });
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == b'*' && b[i + 1] == b'/') {
                i += 1;
            }
            i += 1;
        } else if c == b';' {
            return !first_keyword(&sql[i + 1..]).is_empty();
        }
        i += 1;
    }
    false
}

/// Whether a statement is allowed before preparing it.
fn reading(sql: &str) -> bool {
    match first_keyword(sql).as_str() {
        "SELECT" | "WITH" | "VALUES" | "EXPLAIN" => true,
        "PRAGMA" => {
            let body = sql.trim_start();
            let name: String = body
                .split_whitespace()
                .nth(1)
                .unwrap_or("")
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '.')
                .collect::<String>()
                .to_ascii_lowercase();
            let name = name.rsplit('.').next().unwrap_or("");
            !body.contains('=') && READ_PRAGMAS.contains(&name)
        }
        _ => false,
    }
}

fn columns(stmt: &rusqlite::Statement<'_>) -> Vec<SandboxColumn> {
    stmt.columns()
        .map(|c| SandboxColumn {
            name: c.name().to_owned(),
            decl_type: c.decl_type().map(str::to_owned),
        })
        .collect()
}

/// `(expression, value)` of a numeric comparison: integers stay exact, text decimals compare
/// as numbers.
fn numeric_expr(col: &str) -> String {
    format!(
        "(CASE WHEN typeof({col}) IN ('integer','real') THEN {col} ELSE CAST({col} AS REAL) END)"
    )
}

fn numeric_value(raw: &str) -> Value {
    let raw = raw.trim();
    raw.parse::<i64>().map_or_else(
        |_| {
            raw.replace(',', ".")
                .parse::<f64>()
                .map_or_else(|_| Value::Text(raw.to_owned()), Value::Real)
        },
        Value::Integer,
    )
}

fn like_pattern(value: &str, prefix: bool, suffix: bool) -> String {
    let escaped = value
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!(
        "{}{escaped}{}",
        if prefix { "%" } else { "" },
        if suffix { "%" } else { "" }
    )
}

/// `WHERE …` of the filters and its parameters.
fn where_clause(filters: &[ColumnFilter]) -> (String, Vec<Value>) {
    let mut parts = Vec::new();
    let mut params = Vec::new();
    for f in filters {
        let col = quote(&f.column);
        let text = format!("CAST({col} AS TEXT)");
        let value = f.value.clone().unwrap_or_default();
        let like = |p: &mut Vec<Value>, pre: bool, suf: bool| {
            p.push(Value::Text(like_pattern(&value, pre, suf)));
        };
        let sql = match f.op {
            FilterOp::IsNull => format!("{col} IS NULL"),
            FilterOp::IsNotNull => format!("{col} IS NOT NULL"),
            FilterOp::Contains => {
                like(&mut params, true, true);
                format!("{text} LIKE ? ESCAPE '\\'")
            }
            FilterOp::NotContains => {
                like(&mut params, true, true);
                format!("({col} IS NULL OR {text} NOT LIKE ? ESCAPE '\\')")
            }
            FilterOp::StartsWith => {
                like(&mut params, false, true);
                format!("{text} LIKE ? ESCAPE '\\'")
            }
            FilterOp::EndsWith => {
                like(&mut params, true, false);
                format!("{text} LIKE ? ESCAPE '\\'")
            }
            op => {
                let symbol = match op {
                    FilterOp::Equals => "=",
                    FilterOp::NotEquals => "<>",
                    FilterOp::Greater => ">",
                    FilterOp::GreaterOrEqual => ">=",
                    FilterOp::Less => "<",
                    _ => "<=",
                };
                if f.numeric {
                    params.push(numeric_value(&value));
                    let expr = numeric_expr(&col);
                    if op == FilterOp::NotEquals {
                        format!("({col} IS NULL OR {expr} <> ?)")
                    } else {
                        format!("{expr} {symbol} ?")
                    }
                } else {
                    params.push(Value::Text(value.clone()));
                    if op == FilterOp::NotEquals {
                        format!("({col} IS NULL OR {text} <> ?)")
                    } else {
                        format!("{text} {symbol} ?")
                    }
                }
            }
        };
        parts.push(sql);
    }
    if parts.is_empty() {
        (String::new(), params)
    } else {
        (format!(" WHERE {}", parts.join(" AND ")), params)
    }
}

fn order_clause(sort: &[SortKey]) -> String {
    let mut keys: Vec<String> = sort
        .iter()
        .map(|s| {
            let col = quote(&s.column);
            let expr = if s.numeric { numeric_expr(&col) } else { col };
            format!("{expr} {}", if s.descending { "DESC" } else { "ASC" })
        })
        .collect();
    keys.push("rowid ASC".to_owned());
    format!(" ORDER BY {}", keys.join(", "))
}

fn browse(db: &Path, req: &BrowseTableRequest) -> Result<RowPage, ConnectorError> {
    let conn = open(db)?;
    let table = quote(&req.table);
    let mut probe = conn
        .prepare(&format!("SELECT * FROM {table} LIMIT 0"))
        .map_err(|e| sqlite_err(&e))?;
    let cols = columns(&probe);
    drop(probe.raw_query());
    drop(probe);
    let (filter, params) = where_clause(&req.filters);
    let total: u64 = conn
        .query_row(
            &format!("SELECT count(*) FROM {table}{filter}"),
            params_from_iter(params.iter()),
            |r| r.get::<_, i64>(0),
        )
        .map_err(|e| sqlite_err(&e))?
        .try_into()
        .unwrap_or(0);
    let list = cols
        .iter()
        .map(|c| quote(&c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let sql = format!(
        "SELECT rowid, {list} FROM {table}{filter}{} LIMIT {} OFFSET {}",
        order_clause(&req.sort),
        req.limit,
        req.offset
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| sqlite_err(&e))?;
    let mut rows = stmt
        .query(params_from_iter(params.iter()))
        .map_err(|e| sqlite_err(&e))?;
    let mut out = Vec::new();
    while let Some(row) = rows.next().map_err(|e| sqlite_err(&e))? {
        let rowid = row.get::<_, Option<i64>>(0).ok().flatten();
        let mut cells = Vec::with_capacity(cols.len());
        for i in 0..cols.len() {
            cells.push(cell(
                row.get_ref(i + 1).map_err(|e| sqlite_err(&e))?,
                req.cell_limit,
            ));
        }
        out.push(SandboxRow { rowid, cells });
    }
    Ok(RowPage {
        columns: cols,
        rows: out,
        total,
    })
}

/// Why the progress handler stopped a statement.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Interrupt {
    None,
    Timeout,
    Stopped,
}

fn query(db: &Path, sql: &str, limits: &QueryLimits) -> Result<QueryResult, ConnectorError> {
    let started = Instant::now();
    let done = |outcome: QueryOutcome| QueryResult {
        outcome,
        columns: Vec::new(),
        rows: Vec::new(),
        truncated: false,
        elapsed: started.elapsed(),
    };
    let sql = sql.trim().trim_end_matches(';').trim_end();
    if sql.is_empty() {
        return Ok(done(QueryOutcome::Error("La consulta está vacía".into())));
    }
    if several_statements(sql) {
        return Ok(done(QueryOutcome::Error(
            "Ejecuta una sentencia cada vez".into(),
        )));
    }
    if !reading(sql) {
        return Ok(done(QueryOutcome::ReadOnly(READ_ONLY_MESSAGE.into())));
    }
    let mut conn = open(db)?;
    let deadline = started + limits.timeout;
    let cancel = limits.cancel.clone();
    let reason = std::sync::Arc::new(std::sync::Mutex::new(Interrupt::None));
    {
        let reason = reason.clone();
        conn.progress_handler(
            PROGRESS_STEPS,
            Some(move || {
                let why = if cancel.is_cancelled() {
                    Interrupt::Stopped
                } else if Instant::now() >= deadline {
                    Interrupt::Timeout
                } else {
                    return false;
                };
                if let Ok(mut r) = reason.lock() {
                    *r = why;
                }
                true
            }),
        )
        .map_err(|e| sqlite_err(&e))?;
    }
    let interrupted = |e: &rusqlite::Error| -> Option<QueryOutcome> {
        let is_interrupt = matches!(e, rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::OperationInterrupted);
        if !is_interrupt {
            return None;
        }
        let why = reason.lock().map_or(Interrupt::Stopped, |r| *r);
        Some(if why == Interrupt::Timeout {
            QueryOutcome::Timeout
        } else {
            QueryOutcome::Stopped
        })
    };
    let mut stmt = match conn.prepare(sql) {
        Ok(s) => s,
        Err(rusqlite::Error::MultipleStatement) => {
            return Ok(done(QueryOutcome::Error(
                "Ejecuta una sentencia cada vez".into(),
            )));
        }
        Err(e) => {
            if let Some(o) = interrupted(&e) {
                return Ok(done(o));
            }
            return Ok(done(QueryOutcome::Error(e.to_string())));
        }
    };
    if !stmt.readonly() {
        return Ok(done(QueryOutcome::ReadOnly(READ_ONLY_MESSAGE.into())));
    }
    let cols = columns(&stmt);
    let mut rows_out = Vec::new();
    let mut truncated = false;
    let mut rows = match stmt.query([]) {
        Ok(r) => r,
        Err(e) => {
            return Ok(done(interrupted(&e).unwrap_or_else(|| classify(&e))));
        }
    };
    loop {
        match rows.next() {
            Ok(Some(row)) => {
                if rows_out.len() as u64 >= limits.max_rows {
                    truncated = true;
                    break;
                }
                let mut cells = Vec::with_capacity(cols.len());
                for i in 0..cols.len() {
                    cells.push(cell(
                        row.get_ref(i).map_err(|e| sqlite_err(&e))?,
                        limits.cell_limit,
                    ));
                }
                rows_out.push(cells);
                if limits.cancel.is_cancelled() {
                    return Ok(done(QueryOutcome::Stopped));
                }
                if Instant::now() >= deadline {
                    return Ok(done(QueryOutcome::Timeout));
                }
            }
            Ok(None) => break,
            Err(e) => {
                return Ok(done(interrupted(&e).unwrap_or_else(|| classify(&e))));
            }
        }
    }
    Ok(QueryResult {
        outcome: QueryOutcome::Rows,
        columns: cols,
        rows: rows_out,
        truncated,
        elapsed: started.elapsed(),
    })
}

/// SQLite errors at run time: a write attempt (defensive: never reached through
/// [`reading`]) or anything else.
fn classify(e: &rusqlite::Error) -> QueryOutcome {
    match e {
        rusqlite::Error::SqliteFailure(f, _) if f.code == rusqlite::ErrorCode::ReadOnly => {
            QueryOutcome::ReadOnly(READ_ONLY_MESSAGE.into())
        }
        other => QueryOutcome::Error(other.to_string()),
    }
}

fn tables(db: &Path) -> Result<Vec<SandboxTable>, ConnectorError> {
    let conn = open(db)?;
    let names: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY rowid",
        )
        .and_then(|mut s| {
            s.query_map([], |r| r.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()
        })
        .map_err(|e| sqlite_err(&e))?;
    // Pages of each table and its indexes (`dbstat` is in the bundled SQLite).
    let sizes: Vec<(String, i64)> = conn
        .prepare(
            "SELECT m.tbl_name, sum(s.pgsize) FROM dbstat s JOIN sqlite_schema m ON m.name = s.name GROUP BY m.tbl_name",
        )
        .and_then(|mut s| {
            s.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?
                .collect::<Result<Vec<_>, _>>()
        })
        .unwrap_or_default();
    let mut out = Vec::with_capacity(names.len());
    for name in names {
        let q = quote(&name);
        let rows: i64 = conn
            .query_row(&format!("SELECT count(*) FROM {q}"), [], |r| r.get(0))
            .map_err(|e| sqlite_err(&e))?;
        let stmt = conn
            .prepare(&format!("SELECT * FROM {q} LIMIT 0"))
            .map_err(|e| sqlite_err(&e))?;
        out.push(SandboxTable {
            bytes: sizes
                .iter()
                .find(|(t, _)| t == &name)
                .and_then(|(_, b)| u64::try_from(*b).ok()),
            rows: u64::try_from(rows).unwrap_or(0),
            columns: columns(&stmt),
            name,
        });
    }
    Ok(out)
}

fn whole_cell(
    db: &Path,
    table: &str,
    rowid: i64,
    column: &str,
) -> Result<Option<SqlValue>, ConnectorError> {
    let conn = open(db)?;
    let sql = format!(
        "SELECT {} FROM {} WHERE rowid = ?",
        quote(column),
        quote(table)
    );
    let value = conn.query_row(&sql, [rowid], |r| r.get::<_, Value>(0));
    match value {
        Ok(v) => Ok(Some(match v {
            Value::Null => SqlValue::Null,
            Value::Integer(i) => SqlValue::Integer(i),
            Value::Real(r) => SqlValue::Real(r),
            Value::Text(t) => SqlValue::Text(t),
            Value::Blob(b) => SqlValue::Blob(b),
        })),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(sqlite_err(&e)),
    }
}

#[async_trait]
impl SqlSandbox for SqliteSandbox {
    async fn tables(&self, db: &Path) -> Result<Vec<SandboxTable>, ConnectorError> {
        let db: PathBuf = db.to_path_buf();
        blocking(move || tables(&db)).await
    }

    async fn browse(&self, db: &Path, req: &BrowseTableRequest) -> Result<RowPage, ConnectorError> {
        let db = db.to_path_buf();
        let req = req.clone();
        blocking(move || browse(&db, &req)).await
    }

    async fn query(
        &self,
        db: &Path,
        sql: &str,
        limits: &QueryLimits,
    ) -> Result<QueryResult, ConnectorError> {
        let db = db.to_path_buf();
        let sql = sql.to_owned();
        let limits = limits.clone();
        blocking(move || query(&db, &sql, &limits)).await
    }

    async fn cell(
        &self,
        db: &Path,
        table: &str,
        rowid: i64,
        column: &str,
    ) -> Result<Option<SqlValue>, ConnectorError> {
        let db = db.to_path_buf();
        let (table, column) = (table.to_owned(), column.to_owned());
        blocking(move || whole_cell(&db, &table, rowid, &column)).await
    }
}
