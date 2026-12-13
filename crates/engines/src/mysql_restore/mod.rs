//! Native restore of MySQL/MariaDB dumps (SDD §10.7, §11.5), without the `mysql` client.
//!
//! - The `.sql` is read in *streaming* and cut into statements by [`split::SqlSplitter`]
//!   (quotes, comments, executable comments and `DELIMITER`).
//! - Everything runs on one connection with `FOREIGN_KEY_CHECKS=0` and `UNIQUE_CHECKS=0`
//!   (the dump also sets them in its header).
//! - [`RestoreMode::CreateNew`] runs `CREATE DATABASE` first; [`RestoreMode::ReplaceExisting`]
//!   applies the dump over the existing database (the dump has `DROP … IF EXISTS` for every
//!   object).
//! - With a table filter only the sections of those tables run ([`sections`]).
//! - `USE`, `CREATE DATABASE` and `DROP DATABASE` statements are ignored: a dump never
//!   leaves the database it is restored into.
//! - A `DEFINER` whose account does not exist on the target is removed (with a warning).
//! - Cancellation is checked between statements; a statement in flight is killed.

pub(crate) mod definer;
pub mod sections;
pub mod split;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Opts};
use tokio::io::{AsyncRead, AsyncReadExt};

use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};
use crate::mysql_dump::MySqlConnInfo;
use crate::mysql_dump::conn::{connect, kill_connection, map_err};
use crate::mysql_dump::escape::{quote_ident, quote_str};
use sections::{Section, SectionFilter};
use split::SqlSplitter;

/// Read size of the `.sql` stream.
const READ_CHUNK: usize = 256 * 1024;
/// Longest statement prefix quoted in an error message.
const ERROR_CONTEXT: usize = 160;

/// How the target database is prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RestoreMode {
    /// `CREATE DATABASE` (it must not exist).
    CreateNew,
    /// Over the existing database (it must exist).
    ReplaceExisting,
}

/// Options of [`restore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOptions {
    pub mode: RestoreMode,
    /// Only these tables and views (`None` = everything).
    pub tables: Option<Vec<String>>,
}

/// What a restore did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestoreStats {
    /// Statements executed.
    pub statements: u64,
    /// Bytes of SQL read.
    pub bytes: u64,
    /// Tables and views whose sections ran, in dump order.
    pub tables: Vec<String>,
    /// Things worth telling the user (removed definers…).
    pub warnings: Vec<String>,
}

/// Whether `db` exists.
pub async fn database_exists(conn: &MySqlConnInfo, db: &str) -> Result<bool> {
    let (mut c, _) = connect(conn, None).await?;
    let found: Option<String> = c
        .query_first(format!(
            "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = {}",
            quote_str(db)
        ))
        .await
        .map_err(map_err)?;
    let _ = c.disconnect().await;
    Ok(found.is_some())
}

/// `DROP DATABASE IF EXISTS` (only to undo a `CreateNew` that Arka itself created).
pub async fn drop_database(conn: &MySqlConnInfo, db: &str) -> Result<()> {
    let (mut c, _) = connect(conn, None).await?;
    c.query_drop(format!("DROP DATABASE IF EXISTS {}", quote_ident(db)))
        .await
        .map_err(map_err)?;
    let _ = c.disconnect().await;
    Ok(())
}

/// Exact row count of each base table (`SELECT COUNT(*)`), in the given order. Views and
/// missing tables are left out.
pub async fn count_rows(
    conn: &MySqlConnInfo,
    db: &str,
    tables: &[String],
) -> Result<Vec<(String, u64)>> {
    let (mut c, _) = connect(conn, Some(db)).await?;
    let base: Vec<String> = c
        .query(format!(
            "SELECT TABLE_NAME FROM information_schema.TABLES \
             WHERE TABLE_SCHEMA = {} AND TABLE_TYPE = 'BASE TABLE'",
            quote_str(db)
        ))
        .await
        .map_err(map_err)?;
    let mut out = Vec::new();
    for t in tables.iter().filter(|t| base.contains(t)) {
        let n: Option<u64> = c
            .query_first(format!(
                "SELECT COUNT(*) FROM {}.{}",
                quote_ident(db),
                quote_ident(t)
            ))
            .await
            .map_err(map_err)?;
        out.push((t.clone(), n.unwrap_or(0)));
    }
    let _ = c.disconnect().await;
    Ok(out)
}

/// Restores the dump read from `sql` into `db` (see the module docs). On error the database
/// may be half restored: the caller decides (a `CreateNew` is dropped by the pipeline).
/// `created` is set once the `CREATE DATABASE` of a `CreateNew` succeeded (and only then:
/// the statement fails on a name someone took meanwhile), also when the restore then fails.
pub async fn restore<R>(
    conn: &MySqlConnInfo,
    db: &str,
    opts: &RestoreOptions,
    sql: R,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
    created: &AtomicBool,
) -> Result<RestoreStats>
where
    R: AsyncRead + Unpin + Send,
{
    let exists = database_exists(conn, db).await?;
    match (opts.mode, exists) {
        (RestoreMode::CreateNew, true) => {
            return Err(EngineError::InvalidInput(format!(
                "the database {db} already exists"
            )));
        }
        (RestoreMode::ReplaceExisting, false) => {
            return Err(EngineError::NotFound(format!("database {db}")));
        }
        _ => {}
    }
    let (mut c, aux) = connect(conn, None).await?;
    if opts.mode == RestoreMode::CreateNew {
        c.query_drop(format!(
            "CREATE DATABASE {} CHARACTER SET utf8mb4",
            quote_ident(db)
        ))
        .await
        .map_err(map_err)?;
        created.store(true, Ordering::SeqCst);
    }
    let mut run = Restorer {
        conn: &mut c,
        aux,
        db,
        progress,
        cancel,
        filter: SectionFilter::new(opts.tables.clone()),
        stats: RestoreStats::default(),
        definers: HashMap::new(),
    };
    let result = run.run(sql).await;
    let stats = std::mem::take(&mut run.stats);
    drop(run);
    let _ = c.disconnect().await;
    result.map(|()| stats)
}

struct Restorer<'a> {
    conn: &'a mut Conn,
    aux: Opts,
    db: &'a str,
    progress: &'a dyn ProgressSink,
    cancel: &'a CancellationToken,
    filter: SectionFilter,
    stats: RestoreStats,
    /// Whether each `user@host` definer exists on the target.
    definers: HashMap<(String, String), bool>,
}

impl Restorer<'_> {
    async fn exec(&mut self, sql: &[u8]) -> Result<()> {
        let id = self.conn.id();
        let cancel = self.cancel;
        let done = tokio::select! {
            biased;
            () = cancel.cancelled() => None,
            res = self.conn.query_drop(sql) => Some(res),
        };
        match done {
            Some(res) => res.map_err(map_err),
            None => {
                // The statement in flight is killed so the server does not finish it.
                kill_connection(&self.aux, id).await;
                Err(EngineError::Cancelled)
            }
        }
    }

    async fn run<R: AsyncRead + Unpin + Send>(&mut self, mut sql: R) -> Result<()> {
        for setup in [
            format!("USE {}", quote_ident(self.db)),
            "SET NAMES utf8mb4".to_owned(),
            "SET SESSION FOREIGN_KEY_CHECKS = 0".to_owned(),
            "SET SESSION UNIQUE_CHECKS = 0".to_owned(),
            "SET SESSION sql_mode = 'NO_AUTO_VALUE_ON_ZERO'".to_owned(),
            "SET SESSION time_zone = '+00:00'".to_owned(),
        ] {
            self.exec(setup.as_bytes()).await?;
        }
        let mut splitter = SqlSplitter::new();
        let mut buf = vec![0u8; READ_CHUNK];
        loop {
            if self.cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            let n = sql
                .read(&mut buf)
                .await
                .map_err(|e| EngineError::from_io(&e, "sql dump"))?;
            let chunks = if n == 0 {
                splitter.finish()
            } else {
                self.stats.bytes += n as u64;
                splitter.push(&buf[..n])
            };
            for chunk in chunks {
                for statement in self.filter.accept(chunk) {
                    self.statement(statement).await?;
                }
            }
            self.report();
            if n == 0 {
                return Ok(());
            }
        }
    }

    async fn statement(&mut self, statement: Vec<u8>) -> Result<()> {
        if self.cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        if ignored(&statement) {
            tracing::warn!(statement = %context(&statement), "statement ignored by the restore");
            self.stats
                .warnings
                .push(format!("Sentencia omitida: {}", context(&statement)));
            return Ok(());
        }
        if let Some(table) = self.filter.section().table()
            && self.stats.tables.last().map(String::as_str) != Some(table)
            && !self.stats.tables.iter().any(|t| t == table)
        {
            self.stats.tables.push(table.to_owned());
        }
        let statement = self.definer(statement).await?;
        match self.exec(&statement).await {
            Ok(()) => {
                self.stats.statements += 1;
                self.report();
                Ok(())
            }
            Err(EngineError::Cancelled) => Err(EngineError::Cancelled),
            Err(e) => Err(with_context(e, &statement)),
        }
    }

    /// Removes a `DEFINER` whose account does not exist on the target.
    async fn definer(&mut self, statement: Vec<u8>) -> Result<Vec<u8>> {
        let text = String::from_utf8_lossy(&statement);
        let Some((user, host)) = definer::definer_of(&text) else {
            return Ok(statement);
        };
        let key = (user.clone(), host.clone());
        let exists = match self.definers.get(&key) {
            Some(known) => *known,
            None => {
                let known = self.account_exists(&user, &host).await;
                self.definers.insert(key, known);
                known
            }
        };
        if exists {
            return Ok(statement);
        }
        let stripped = definer::strip(&text);
        let message = format!(
            "Se quitó DEFINER=`{user}`@`{host}` (no existe en el destino) de {}",
            context(stripped.as_bytes())
        );
        tracing::warn!("{message}");
        self.stats.warnings.push(message);
        Ok(stripped.into_bytes())
    }

    /// `mysql.user` when readable; otherwise only the current account counts as existing.
    async fn account_exists(&mut self, user: &str, host: &str) -> bool {
        let sql = format!(
            "SELECT COUNT(*) FROM mysql.user WHERE User = {} AND Host = {}",
            quote_str(user),
            quote_str(host)
        );
        match self.conn.query_first::<u64, _>(sql).await {
            Ok(n) => n.unwrap_or(0) > 0,
            Err(_) => {
                let current: Option<String> = self
                    .conn
                    .query_first("SELECT CURRENT_USER()")
                    .await
                    .ok()
                    .flatten();
                current.is_some_and(|c| c == format!("{user}@{host}"))
            }
        }
    }

    fn report(&self) {
        let current = match self.filter.section() {
            Section::Header => None,
            Section::Table(t)
            | Section::View(t)
            | Section::Trigger(t)
            | Section::Routine(t)
            | Section::Event(t) => Some(t.clone()),
        };
        self.progress.report(Progress {
            bytes_done: self.stats.bytes,
            bytes_total: None,
            items_done: self.stats.statements,
            items_total: None,
            current_item: current,
        });
    }
}

/// Statements a restore never runs: they would leave (or remove) the target database.
fn ignored(statement: &[u8]) -> bool {
    let head: String = statement
        .iter()
        .take(32)
        .map(|b| b.to_ascii_uppercase() as char)
        .collect();
    let words: Vec<&str> = head.split_ascii_whitespace().collect();
    matches!(
        words.as_slice(),
        ["USE", ..] | ["CREATE", "DATABASE" | "SCHEMA", ..] | ["DROP", "DATABASE" | "SCHEMA", ..]
    )
}

fn context(statement: &[u8]) -> String {
    let text = String::from_utf8_lossy(statement);
    let one_line: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(ERROR_CONTEXT)
        .collect();
    if text.chars().count() > ERROR_CONTEXT {
        format!("{one_line}…")
    } else {
        one_line
    }
}

/// Adds the statement that failed to the error message, keeping its classification.
fn with_context(error: EngineError, statement: &[u8]) -> EngineError {
    let ctx = context(statement);
    match error {
        EngineError::Protocol(m) => EngineError::Protocol(format!("{m} en: {ctx}")),
        EngineError::PermissionDenied(m) => EngineError::PermissionDenied(format!("{m} en: {ctx}")),
        EngineError::NotFound(m) => EngineError::NotFound(format!("{m} en: {ctx}")),
        EngineError::InvalidInput(m) => EngineError::InvalidInput(format!("{m} en: {ctx}")),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_that_leave_the_database_are_ignored() {
        assert!(ignored(b"USE `other`"));
        assert!(ignored(b"use other"));
        assert!(ignored(b"CREATE DATABASE x"));
        assert!(ignored(b"DROP  SCHEMA IF EXISTS x"));
        assert!(!ignored(b"CREATE TABLE `use` (a INT)"));
        assert!(!ignored(b"DROP TABLE IF EXISTS `database`"));
    }

    #[test]
    fn errors_keep_their_class_and_get_the_statement() {
        let e = with_context(
            EngineError::Protocol("syntax (1064)".into()),
            b"INSERT INTO x\nVALUES (1)",
        );
        assert!(
            matches!(&e, EngineError::Protocol(m) if m.ends_with("en: INSERT INTO x VALUES (1)"))
        );
        let e = with_context(EngineError::Lock("deadlock".into()), b"x");
        assert!(e.is_transient());
        let long = vec![b'a'; 500];
        assert!(context(&long).ends_with('…'));
    }
}
