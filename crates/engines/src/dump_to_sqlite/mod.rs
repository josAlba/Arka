//! A dump of MySQL/MariaDB or PostgreSQL → a SQLite database, streamed (SDD §14.13).
//!
//! - **MySQL**: statements split like the `mysql` client does ([`SqlSplitter`]: quotes,
//!   comments, executable comments, `DELIMITER ;;`); `CREATE TABLE` parsed with `sqlparser`
//!   (tolerant fallback, [`ddl`]); multi-row `INSERT`s parsed by a fast literal reader
//!   ([`values`]: escapes, `0x…`, `X'…'`, `b'…'`, `_binary`).
//! - **PostgreSQL** (plain `pg_dump`): [`PgSplitter`] (dollar quoting, `E'…'`, meta-commands)
//!   and `COPY … FROM stdin` in text format (`\N`, escapes, `bytea` in hex); primary keys and
//!   indexes arrive after the data (`ALTER TABLE … ADD CONSTRAINT`, `CREATE INDEX`).
//! - Types: see [`types`]. Primary keys are kept (as `PRIMARY KEY` in MySQL, as a unique index
//!   in PostgreSQL); secondary indexes are optional and created at the end; views, routines,
//!   triggers, events and enum types are listed with their SQL, not converted.
//! - The SQL side runs on a blocking thread fed by a bounded channel: the async reader never
//!   waits for SQLite, and SQLite never waits for the network more than one chunk.
//! - Rows go in transactions of 50 000; the cancellation is checked every 2 000 rows and
//!   between statements. A failed or cancelled conversion leaves nothing at `target`.

mod convert;
pub mod ddl;
pub mod pgsplit;
pub mod types;
pub mod values;
mod writer;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::io::{AsyncRead, AsyncReadExt};

pub use ddl::SqlDialect;
pub use pgsplit::{PgChunk, PgSplitter};
pub use types::ColumnKind;
pub use writer::{quote, remove_database};

use crate::common::{CancellationToken, EngineError, ProgressSink, Result};
use crate::mysql_restore::split::{Chunk, SqlSplitter};

/// What to convert.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConvertOptions {
    /// `None`: every table.
    pub tables: Option<Vec<String>>,
    /// The first `n` rows of each table.
    pub sample_rows: Option<u64>,
    /// Create the secondary indexes at the end.
    pub create_indexes: bool,
}

impl ConvertOptions {
    #[must_use]
    pub fn selects(&self, table: &str) -> bool {
        self.tables
            .as_ref()
            .is_none_or(|t| t.iter().any(|n| n == table))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnReport {
    pub name: String,
    pub original_type: String,
    pub sqlite_type: String,
    pub kind: ColumnKind,
    pub nullable: bool,
    pub primary_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexReport {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    pub created: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableReport {
    pub name: String,
    pub columns: Vec<ColumnReport>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<IndexReport>,
    pub rows: u64,
    pub sampled: bool,
    pub create_sql: String,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectReport {
    pub kind: String,
    pub name: String,
    pub sql: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConversionReport {
    pub tables: Vec<TableReport>,
    pub objects: Vec<ObjectReport>,
    pub warnings: Vec<String>,
    pub bytes_read: u64,
}

/// Size of the chunks read from the dump.
const CHUNK: usize = 256 * 1024;

/// Converts the dump read from `sql` into a new SQLite database at `target` (see the module
/// docs). Progress: `bytes_done` = SQL read, `items_done` = rows inserted, `current_item` =
/// the table.
pub async fn convert<R>(
    mut sql: R,
    dialect: SqlDialect,
    target: &Path,
    opts: &ConvertOptions,
    progress: Arc<dyn ProgressSink>,
    cancel: &CancellationToken,
) -> Result<ConversionReport>
where
    R: AsyncRead + Unpin + Send,
{
    let (tx, rx) = tokio::sync::mpsc::channel::<Vec<u8>>(8);
    // Stops the worker when reading fails (or the caller cancels).
    let stop = cancel.child_token();
    let worker = {
        let target: PathBuf = target.to_path_buf();
        let opts = opts.clone();
        let cancel = stop.clone();
        tokio::task::spawn_blocking(move || {
            let result = run(rx, dialect, &target, &opts, &*progress, &cancel);
            if result.is_err() {
                remove_database(&target);
            }
            result
        })
    };
    let mut buf = vec![0u8; CHUNK];
    let pumped: Result<()> = async {
        loop {
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            let n = sql
                .read(&mut buf)
                .await
                .map_err(|e| EngineError::from_io(&e, "dump"))?;
            if n == 0 {
                return Ok(());
            }
            if tx.send(buf[..n].to_vec()).await.is_err() {
                // The worker stopped (its error is the one that counts).
                return Ok(());
            }
        }
    }
    .await;
    drop(tx);
    if pumped.is_err() {
        stop.cancel();
    }
    let result = worker
        .await
        .map_err(|e| EngineError::Internal(format!("conversion thread: {e}")))?;
    match (pumped, result) {
        (Err(e), _) => {
            remove_database(target);
            Err(e)
        }
        (Ok(()), result) => result,
    }
}

fn run(
    mut rx: tokio::sync::mpsc::Receiver<Vec<u8>>,
    dialect: SqlDialect,
    target: &Path,
    opts: &ConvertOptions,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<ConversionReport> {
    let mut conv = convert::Converter::new(dialect, target, opts, progress, cancel)?;
    let mut bytes = 0u64;
    match dialect {
        SqlDialect::MySql => {
            let mut splitter = SqlSplitter::new();
            let feed = |conv: &mut convert::Converter<'_>, chunks: Vec<Chunk>| -> Result<()> {
                for chunk in chunks {
                    match chunk {
                        Chunk::Statement(s) => conv.mysql_statement(&s)?,
                        Chunk::Comment(c) => conv.comment(&c),
                    }
                }
                Ok(())
            };
            while let Some(data) = rx.blocking_recv() {
                bytes += data.len() as u64;
                let chunks = splitter.push(&data);
                feed(&mut conv, chunks)?;
                conv.set_bytes(bytes);
            }
            let chunks = splitter.finish();
            feed(&mut conv, chunks)?;
        }
        SqlDialect::Postgres => {
            let mut splitter = PgSplitter::new();
            let feed = |conv: &mut convert::Converter<'_>, chunks: Vec<PgChunk>| -> Result<()> {
                for chunk in chunks {
                    match chunk {
                        PgChunk::Statement(s) => conv.pg_statement(&s)?,
                        PgChunk::CopyLine(l) => conv.copy_line(&l)?,
                        PgChunk::CopyEnd => conv.copy_end(),
                    }
                }
                Ok(())
            };
            while let Some(data) = rx.blocking_recv() {
                bytes += data.len() as u64;
                let chunks = splitter.push(&data);
                feed(&mut conv, chunks)?;
                conv.set_bytes(bytes);
            }
            let chunks = splitter.finish();
            feed(&mut conv, chunks)?;
        }
    }
    conv.set_bytes(bytes);
    conv.finish()
}

#[cfg(test)]
mod tests;
