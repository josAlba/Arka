//! The SQLite side of a conversion: a fresh file, big transactions, cached `INSERT`s and the
//! indexes at the end. Runs on a blocking thread.

use std::path::Path;

use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, params_from_iter};

use crate::common::{EngineError, Result};

/// Rows per transaction.
const COMMIT_EVERY: u64 = 50_000;

/// `"name"` with its quotes doubled.
#[must_use]
pub fn quote(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

pub(crate) fn map_err(e: &rusqlite::Error, context: &str) -> EngineError {
    if let rusqlite::Error::SqliteFailure(f, _) = e {
        match f.code {
            ErrorCode::DiskFull => return EngineError::DiskFull(format!("{context}: {e}")),
            ErrorCode::CannotOpen | ErrorCode::PermissionDenied | ErrorCode::ReadOnly => {
                return EngineError::PermissionDenied(format!("{context}: {e}"));
            }
            _ => {}
        }
    }
    EngineError::Io(format!("{context}: {e}"))
}

/// Deletes a database and its journal files.
pub fn remove_database(path: &Path) {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let mut p = path.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(std::path::PathBuf::from(p));
    }
}

pub(crate) struct Writer {
    conn: Connection,
    pending: u64,
}

impl Writer {
    pub(crate) fn create(path: &Path) -> Result<Self> {
        remove_database(path);
        let conn = Connection::open(path).map_err(|e| map_err(&e, "open"))?;
        // A throwaway database: no journal, no fsync; it is rebuilt if anything fails.
        conn.execute_batch(
            "PRAGMA journal_mode = OFF;
             PRAGMA synchronous = OFF;
             PRAGMA locking_mode = EXCLUSIVE;
             PRAGMA temp_store = MEMORY;
             PRAGMA cache_size = -65536;
             PRAGMA foreign_keys = OFF;
             BEGIN;",
        )
        .map_err(|e| map_err(&e, "configure"))?;
        conn.set_prepared_statement_cache_capacity(128);
        Ok(Self { conn, pending: 0 })
    }

    pub(crate) fn execute(&self, sql: &str) -> Result<()> {
        self.conn
            .execute_batch(sql)
            .map_err(|e| map_err(&e, "create"))
    }

    /// Inserts a row. `Ok(false)` when a constraint rejects it (a duplicated key).
    pub(crate) fn insert(&mut self, sql: &str, values: &[Value]) -> Result<bool> {
        let mut stmt = self
            .conn
            .prepare_cached(sql)
            .map_err(|e| map_err(&e, "prepare"))?;
        match stmt.execute(params_from_iter(values.iter())) {
            Ok(_) => {}
            Err(rusqlite::Error::SqliteFailure(f, _))
                if f.code == ErrorCode::ConstraintViolation =>
            {
                return Ok(false);
            }
            Err(e) => return Err(map_err(&e, "insert")),
        }
        drop(stmt);
        self.pending += 1;
        if self.pending >= COMMIT_EVERY {
            self.commit()?;
        }
        Ok(true)
    }

    fn commit(&mut self) -> Result<()> {
        self.conn
            .execute_batch("COMMIT; BEGIN;")
            .map_err(|e| map_err(&e, "commit"))?;
        self.pending = 0;
        Ok(())
    }

    /// Commits the rows, runs `finally` (the indexes) and closes the file.
    pub(crate) fn finish(self, finally: &[String]) -> Result<Vec<std::result::Result<(), String>>> {
        self.conn
            .execute_batch("COMMIT;")
            .map_err(|e| map_err(&e, "commit"))?;
        let mut outcomes = Vec::with_capacity(finally.len());
        for sql in finally {
            outcomes.push(self.conn.execute_batch(sql).map_err(|e| e.to_string()));
        }
        self.conn
            .execute_batch("PRAGMA locking_mode = NORMAL; PRAGMA optimize;")
            .map_err(|e| map_err(&e, "close"))?;
        self.conn.close().map_err(|(_, e)| map_err(&e, "close"))?;
        Ok(outcomes)
    }
}
