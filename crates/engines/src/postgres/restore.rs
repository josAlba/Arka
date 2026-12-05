//! Restores of plain dumps with `psql` (SDD §10.7, §11.5).
//!
//! - `CreateNew` runs `CREATE DATABASE` first (it must not exist); `ReplaceExisting` needs the
//!   database and applies the dump over it (the dumps have `DROP … IF EXISTS`).
//! - Everything runs in one transaction with `ON_ERROR_STOP`: a failed or cancelled restore
//!   leaves the database as it was (a `CreateNew` is dropped by the pipeline).
//! - With a table filter the dump goes through [`super::filter::TocFilter`].

use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use sqlx::{Connection, Row};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};

use super::dump::collect_stderr;
use super::filter::TocFilter;
use super::{
    PgConnInfo, classify_tool_error, connect, connect_admin, conninfo_dbname, map_err, quote_ident,
    relations, split_table, tools,
};
use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};

const READ_CHUNK: usize = 256 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

/// How the target database is prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgRestoreMode {
    CreateNew,
    ReplaceExisting,
}

/// Options of [`restore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgRestoreOptions {
    pub mode: PgRestoreMode,
    /// Only these tables (`None` = everything).
    pub tables: Option<Vec<String>>,
}

/// What a restore did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PgRestoreStats {
    pub statements: u64,
    /// Bytes of SQL read.
    pub bytes: u64,
    /// Tables and views whose entries ran, in dump order.
    pub tables: Vec<String>,
    pub warnings: Vec<String>,
}

/// Whether `db` exists.
pub async fn database_exists(info: &PgConnInfo, db: &str) -> Result<bool> {
    let mut conn = connect_admin(info).await?;
    let found = sqlx::query("SELECT 1 FROM pg_database WHERE datname = $1")
        .bind(db)
        .fetch_optional(&mut conn)
        .await
        .map_err(map_err)?;
    let _ = conn.close().await;
    Ok(found.is_some())
}

/// `CREATE DATABASE` (UTF-8, from `template0` so it starts empty).
pub async fn create_database(info: &PgConnInfo, db: &str) -> Result<()> {
    let mut conn = connect_admin(info).await?;
    // The only dynamic part is a quoted identifier (`quote_ident`).
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "CREATE DATABASE {} TEMPLATE template0 ENCODING 'UTF8'",
        quote_ident(db)
    )))
    .execute(&mut conn)
    .await
    .map_err(map_err)?;
    let _ = conn.close().await;
    Ok(())
}

/// `DROP DATABASE IF EXISTS … WITH (FORCE)` (only to undo a `CreateNew` of Arka).
pub async fn drop_database(info: &PgConnInfo, db: &str) -> Result<()> {
    let mut conn = connect_admin(info).await?;
    // The only dynamic part is a quoted identifier (`quote_ident`).
    let force = sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE IF EXISTS {} WITH (FORCE)",
        quote_ident(db)
    )))
    .execute(&mut conn)
    .await;
    if force.is_err() {
        // Before PostgreSQL 13 there is no `FORCE`.
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE IF EXISTS {}",
            quote_ident(db)
        )))
        .execute(&mut conn)
        .await
        .map_err(map_err)?;
    }
    let _ = conn.close().await;
    Ok(())
}

/// Exact rows of each base table, in the given order (views and missing tables left out).
pub async fn count_rows(
    info: &PgConnInfo,
    db: &str,
    tables: &[String],
) -> Result<Vec<(String, u64)>> {
    let mut conn = connect(info, Some(db)).await?;
    let base: Vec<(String, String)> = relations(&mut conn)
        .await?
        .into_iter()
        .filter(|(_, _, kind)| kind == "r" || kind == "p")
        .map(|(s, n, _)| (s, n))
        .collect();
    let mut out = Vec::new();
    for name in tables {
        let (schema, table) = split_table(name);
        if !base.contains(&(schema.clone(), table.clone())) {
            continue;
        }
        // The only dynamic parts are quoted identifiers (`quote_ident`).
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT count(*) FROM {}.{}",
            quote_ident(&schema),
            quote_ident(&table)
        )))
        .fetch_one(&mut conn)
        .await
        .map_err(map_err)?;
        let n: i64 = row.try_get(0).map_err(map_err)?;
        out.push((name.clone(), u64::try_from(n).unwrap_or(0)));
    }
    let _ = conn.close().await;
    Ok(out)
}

/// The arguments of `psql` (the password is never one of them).
pub(crate) fn psql_args(info: &PgConnInfo, db: &str) -> Vec<String> {
    vec![
        "--no-psqlrc".to_owned(),
        "--quiet".to_owned(),
        "--no-password".to_owned(),
        "--single-transaction".to_owned(),
        "--set=ON_ERROR_STOP=1".to_owned(),
        format!("--host={}", info.host),
        format!("--port={}", info.port),
        format!("--username={}", info.user),
        format!("--dbname={}", conninfo_dbname(db)),
        "--file=-".to_owned(),
    ]
}

/// Restores the dump read from `sql` into `db` (see the module docs). `created` is set once
/// the `CREATE DATABASE` of a `CreateNew` succeeded (it fails on a name someone took
/// meanwhile), also when the restore then fails.
pub async fn restore<R>(
    info: &PgConnInfo,
    db: &str,
    opts: &PgRestoreOptions,
    mut sql: R,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
    created: &AtomicBool,
) -> Result<PgRestoreStats>
where
    R: AsyncRead + Unpin + Send,
{
    let exists = database_exists(info, db).await?;
    match (opts.mode, exists) {
        (PgRestoreMode::CreateNew, true) => {
            return Err(EngineError::InvalidInput(format!(
                "the database {db} already exists"
            )));
        }
        (PgRestoreMode::ReplaceExisting, false) => {
            return Err(EngineError::NotFound(format!("database {db}")));
        }
        _ => {}
    }
    let psql = tools::find("psql", None).await?;
    let replace = opts.mode == PgRestoreMode::ReplaceExisting;
    let settings = {
        let mut conn = connect_admin(info).await?;
        let rows = sqlx::query("SELECT name FROM pg_settings")
            .fetch_all(&mut conn)
            .await
            .map_err(map_err)?;
        let _ = conn.close().await;
        rows.iter()
            .filter_map(|r| r.try_get::<String, _>(0).ok())
            .collect::<Vec<_>>()
    };
    let existing = if replace && opts.tables.is_some() {
        let mut conn = connect(info, Some(db)).await?;
        let rels = relations(&mut conn).await?;
        let _ = conn.close().await;
        rels.into_iter().map(|(s, n, _)| (s, n)).collect()
    } else {
        Vec::new()
    };
    if opts.mode == PgRestoreMode::CreateNew {
        create_database(info, db).await?;
        created.store(true, Ordering::SeqCst);
    }
    tracing::info!(db, tool = %psql.version_text, mode = ?opts.mode, "psql restore started");
    let mut child = crate::process::command(&psql.path)
        .args(psql_args(info, db))
        .envs(info.env(psql.major))
        // Notices of `DROP … IF EXISTS` are noise.
        .env("PGOPTIONS", "-c client_min_messages=warning")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| EngineError::from_io(&e, &psql.path.display().to_string()))?;
    let stderr = collect_stderr(child.stderr.take());
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| EngineError::Internal("psql without stdin".to_owned()))?;
    let mut filter =
        TocFilter::new(opts.tables.as_deref(), replace, existing).with_known_settings(settings);
    let mut stats = PgRestoreStats::default();
    let mut buf = vec![0u8; READ_CHUNK];
    let mut out = Vec::with_capacity(READ_CHUNK + 4096);
    let mut last = Instant::now()
        .checked_sub(PROGRESS_INTERVAL)
        .unwrap_or_else(Instant::now);
    let fed: Result<()> = async {
        loop {
            if cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
            let n = sql
                .read(&mut buf)
                .await
                .map_err(|e| EngineError::from_io(&e, "sql dump"))?;
            out.clear();
            if n == 0 {
                filter.finish(&mut out);
            } else {
                stats.bytes += n as u64;
                filter.push(buf.get(..n).unwrap_or_default(), &mut out);
            }
            if !out.is_empty() {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(EngineError::Cancelled),
                    res = stdin.write_all(&out) => {
                        // psql stopped reading: its exit status says why.
                        if res.is_err() {
                            return Ok(());
                        }
                    }
                }
            }
            if n == 0 || last.elapsed() >= PROGRESS_INTERVAL {
                last = Instant::now();
                progress.report(Progress {
                    bytes_done: stats.bytes,
                    bytes_total: None,
                    items_done: filter.statements,
                    items_total: None,
                    current_item: filter.tables.last().cloned(),
                });
            }
            if n == 0 {
                return Ok(());
            }
        }
    }
    .await;
    drop(stdin);
    if let Err(e) = fed {
        let _ = child.kill().await;
        return Err(e);
    }
    let status = tokio::select! {
        biased;
        () = cancel.cancelled() => {
            let _ = child.kill().await;
            return Err(EngineError::Cancelled);
        }
        status = child.wait() => status.map_err(|e| EngineError::from_io(&e, "psql"))?,
    };
    let stderr = stderr.await.unwrap_or_default();
    if !status.success() {
        tracing::warn!(db, %status, "psql restore failed");
        return Err(classify_tool_error("psql", &stderr));
    }
    for line in stderr.lines().filter(|l| l.contains("WARNING")) {
        stats.warnings.push(line.trim().to_owned());
    }
    stats.statements = filter.statements;
    stats.tables = std::mem::take(&mut filter.tables);
    stats
        .warnings
        .splice(0..0, std::mem::take(&mut filter.warnings));
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use secrecy::SecretString;

    use super::*;

    #[test]
    fn psql_runs_in_one_transaction_without_the_password_in_its_arguments() {
        let info = PgConnInfo::new("db", 5432, "u", SecretString::from("hunter2"));
        let args = psql_args(&info, "shop");
        assert!(!args.iter().any(|a| a.contains("hunter2")));
        assert!(args.contains(&"--single-transaction".to_owned()));
        assert!(args.contains(&"--set=ON_ERROR_STOP=1".to_owned()));
        assert!(args.contains(&"--no-psqlrc".to_owned()));
    }
}
