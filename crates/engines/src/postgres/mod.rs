//! PostgreSQL (SDD §11.2, ADR-007): inspection with `sqlx`, dumps with `pg_dump` (plain
//! `.sql`) and restores with `psql`.
//!
//! - The password travels in `PGPASSWORD` (never on a command line) and TLS in `PGSSLMODE`.
//! - The client tools are found by [`tools`]: `pg_dump` must be at least as new as the server.
//! - Dumps are portable: `--no-owner --no-privileges` (like the removed `DEFINER`s of MySQL)
//!   and `--clean --if-exists`, so a dump can replace an existing database.
//! - Restores run in one transaction (`psql --single-transaction -v ON_ERROR_STOP=1`): a failed
//!   restore leaves the database as it was. See [`restore`] and [`filter`].

pub(crate) mod dump;
pub mod filter;
mod restore;
pub mod tools;

use std::sync::Once;
use std::time::{Duration, Instant};

use secrecy::{ExposeSecret, SecretString};
use sqlx::postgres::{PgConnectOptions, PgConnection, PgSslMode};
use sqlx::{Connection, Row};

use crate::common::{EngineError, Result};

pub use dump::{PgDumpOptions, PgDumpStats, PgTableStats, dump};
pub use restore::{
    PgRestoreMode, PgRestoreOptions, PgRestoreStats, count_rows, create_database, database_exists,
    drop_database, restore,
};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// TLS of the connection (`sslmode`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PgTls {
    Disable,
    #[default]
    Prefer,
    Require,
    /// Certificate chain verified (not the host name: used through an SSH tunnel).
    VerifyCa,
    VerifyFull,
    /// To the TLS pinning proxy of `tls_pin` on `127.0.0.1`: TLS (`require`) with its
    /// throwaway certificate and without channel binding, which would bind to that certificate
    /// (the proxy already verified the server). Plain SCRAM-SHA-256 is then used.
    Loopback,
}

impl PgTls {
    /// The value of `PGSSLMODE`.
    #[must_use]
    pub const fn as_libpq(self) -> &'static str {
        match self {
            Self::Disable => "disable",
            Self::Prefer => "prefer",
            Self::Require | Self::Loopback => "require",
            Self::VerifyCa => "verify-ca",
            Self::VerifyFull => "verify-full",
        }
    }

    const fn sqlx(self) -> PgSslMode {
        match self {
            Self::Disable => PgSslMode::Disable,
            Self::Prefer => PgSslMode::Prefer,
            Self::Require | Self::Loopback => PgSslMode::Require,
            Self::VerifyCa => PgSslMode::VerifyCa,
            Self::VerifyFull => PgSslMode::VerifyFull,
        }
    }

    const fn verifies(self) -> bool {
        matches!(self, Self::VerifyCa | Self::VerifyFull)
    }
}

/// Connection data. `Debug` does not show the password.
#[derive(Debug, Clone)]
pub struct PgConnInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: SecretString,
    pub tls: PgTls,
}

impl PgConnInfo {
    pub fn new(
        host: impl Into<String>,
        port: u16,
        user: impl Into<String>,
        password: SecretString,
    ) -> Self {
        Self {
            host: host.into(),
            port,
            user: user.into(),
            password,
            tls: PgTls::default(),
        }
    }

    /// Environment of `pg_dump`/`psql`: the password, TLS and timeouts (nothing secret on the
    /// command line). `tool_major` decides whether `sslrootcert=system` is understood.
    pub(crate) fn env(&self, tool_major: u32) -> Vec<(&'static str, String)> {
        let mut env = vec![
            ("PGPASSWORD", self.password.expose_secret().to_owned()),
            ("PGSSLMODE", self.tls.as_libpq().to_owned()),
            // Arka never uses GSSAPI encryption: TLS (or its pinning proxy) protects the way.
            ("PGGSSENCMODE", "disable".to_owned()),
            ("PGCONNECT_TIMEOUT", CONNECT_TIMEOUT.as_secs().to_string()),
            ("PGAPPNAME", "arka".to_owned()),
            ("PGCLIENTENCODING", "UTF8".to_owned()),
            // No `~/.pgpass` nor service file: only what Arka knows.
            ("PGPASSFILE", null_device().to_owned()),
            ("PGSERVICEFILE", null_device().to_owned()),
        ];
        if self.tls.verifies() && tool_major >= 16 {
            env.push(("PGSSLROOTCERT", "system".to_owned()));
        }
        if self.tls == PgTls::Loopback {
            env.push(("PGCHANNELBINDING", "disable".to_owned()));
        }
        env
    }
}

const fn null_device() -> &'static str {
    if cfg!(windows) { "NUL" } else { "/dev/null" }
}

/// `dbname='…'` for the `-d` option of the tools (a name with `=` is not a conninfo).
pub(crate) fn conninfo_dbname(db: &str) -> String {
    let escaped = db.replace('\\', "\\\\").replace('\'', "\\'");
    format!("dbname='{escaped}'")
}

/// `"name"` with inner quotes doubled.
#[must_use]
pub fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// `orders` → (`public`, `orders`); `sales.orders` → (`sales`, `orders`).
#[must_use]
pub fn split_table(name: &str) -> (String, String) {
    match name.split_once('.') {
        Some((schema, table)) if !schema.is_empty() && !table.is_empty() => {
            (schema.to_owned(), table.to_owned())
        }
        _ => ("public".to_owned(), name.to_owned()),
    }
}

/// The name Arka shows for a relation: `orders` in `public`, else `schema.orders`.
#[must_use]
pub fn display_name(schema: &str, name: &str) -> String {
    if schema == "public" {
        name.to_owned()
    } else {
        format!("{schema}.{name}")
    }
}

fn ensure_crypto_provider() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Classifies a `sqlx` error (SQLSTATE codes, SDD §10.3).
pub(crate) fn map_err(err: sqlx::Error) -> EngineError {
    match err {
        sqlx::Error::Database(db) => {
            let code = db.code().map(|c| c.into_owned()).unwrap_or_default();
            let msg = format!("{} ({code})", db.message());
            match code.as_str() {
                "28P01" | "28000" => EngineError::Auth(msg),
                "3D000" | "42P01" | "3F000" => EngineError::NotFound(msg),
                "42501" => EngineError::PermissionDenied(msg),
                "40P01" | "55P03" | "53300" | "40001" => EngineError::Lock(msg),
                "57P01" | "57P02" | "57P03" | "08000" | "08003" | "08006" => {
                    EngineError::Network(msg)
                }
                "57014" => EngineError::Timeout(msg),
                "42P04" => EngineError::InvalidInput(msg),
                _ => EngineError::Protocol(msg),
            }
        }
        sqlx::Error::Io(e) => EngineError::from_io(&e, "postgres"),
        sqlx::Error::Tls(e) => EngineError::Tls(e.to_string()),
        sqlx::Error::PoolTimedOut => EngineError::Timeout("postgres pool timed out".to_owned()),
        sqlx::Error::Configuration(e) => EngineError::InvalidInput(e.to_string()),
        other => EngineError::Protocol(other.to_string()),
    }
}

/// Opens a connection to `db` (`postgres` when `None`).
pub(crate) async fn connect(info: &PgConnInfo, db: Option<&str>) -> Result<PgConnection> {
    ensure_crypto_provider();
    let opts = PgConnectOptions::new_without_pgpass()
        .host(&info.host)
        .port(info.port)
        .username(&info.user)
        .password(info.password.expose_secret())
        .database(db.unwrap_or("postgres"))
        .ssl_mode(info.tls.sqlx())
        .application_name("arka")
        .statement_cache_capacity(0);
    tracing::debug!(host = %info.host, port = info.port, user = %info.user, tls = ?info.tls, "connecting to postgres");
    match tokio::time::timeout(CONNECT_TIMEOUT, PgConnection::connect_with(&opts)).await {
        Ok(res) => res.map_err(map_err),
        Err(_) => Err(EngineError::Timeout(format!(
            "postgres connection not established after {}s",
            CONNECT_TIMEOUT.as_secs()
        ))),
    }
}

/// Maintenance connection: `postgres`, or `template1` when the user cannot open `postgres`.
pub(crate) async fn connect_admin(info: &PgConnInfo) -> Result<PgConnection> {
    match connect(info, None).await {
        Err(EngineError::NotFound(_) | EngineError::PermissionDenied(_)) => {
            connect(info, Some("template1")).await
        }
        other => other,
    }
}

/// The folder where the cluster keeps its data (`SHOW data_directory`, SDD §10.9). Only
/// superusers and `pg_read_all_settings` may read it: otherwise `None`.
pub async fn data_directory(info: &PgConnInfo) -> Result<Option<String>> {
    let mut conn = connect_admin(info).await?;
    let dir = match sqlx::query_scalar::<_, String>("SHOW data_directory")
        .fetch_one(&mut conn)
        .await
        .map_err(map_err)
    {
        Ok(dir) => Some(dir),
        Err(EngineError::PermissionDenied(_)) => None,
        Err(e) => {
            let _ = conn.close().await;
            return Err(e);
        }
    };
    let _ = conn.close().await;
    Ok(dir.filter(|d| !d.trim().is_empty()))
}

/// Result of [`probe`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgProbe {
    pub latency: Duration,
    /// `16.4`.
    pub server_version: String,
    pub server_major: u32,
}

/// Connects, authenticates and reads the version.
pub async fn probe(info: &PgConnInfo) -> Result<PgProbe> {
    let started = Instant::now();
    let mut conn = connect_admin(info).await?;
    let latency = started.elapsed();
    let probe = server_version(&mut conn, latency).await;
    let _ = conn.close().await;
    probe
}

async fn server_version(conn: &mut PgConnection, latency: Duration) -> Result<PgProbe> {
    let row = sqlx::query(
        "SELECT current_setting('server_version'), current_setting('server_version_num')::int",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(map_err)?;
    let version: String = row.try_get(0).map_err(map_err)?;
    let num: i32 = row.try_get(1).map_err(map_err)?;
    Ok(PgProbe {
        latency,
        server_version: version
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_owned(),
        server_major: u32::try_from(num / 10_000).unwrap_or(0),
    })
}

/// A database of the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgDatabase {
    pub name: String,
    pub size_bytes: Option<u64>,
}

/// Databases the user can connect to (no templates).
pub async fn list_databases(info: &PgConnInfo) -> Result<Vec<PgDatabase>> {
    let mut conn = connect_admin(info).await?;
    let rows = sqlx::query(
        "SELECT datname, \
                CASE WHEN has_database_privilege(datname, 'CONNECT') \
                     THEN pg_database_size(datname) END \
         FROM pg_database \
         WHERE NOT datistemplate AND datallowconn \
           AND has_database_privilege(datname, 'CONNECT') \
         ORDER BY datname",
    )
    .fetch_all(&mut conn)
    .await
    .map_err(map_err)?;
    let _ = conn.close().await;
    rows.iter()
        .map(|r| {
            Ok(PgDatabase {
                name: r.try_get(0).map_err(map_err)?,
                size_bytes: r
                    .try_get::<Option<i64>, _>(1)
                    .map_err(map_err)?
                    .and_then(|s| u64::try_from(s).ok()),
            })
        })
        .collect()
}

/// What a relation is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PgRelKind {
    Table,
    View,
}

/// A table or view of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgTable {
    /// `orders`, or `schema.orders` outside `public`.
    pub name: String,
    pub kind: PgRelKind,
    /// Estimated rows (`reltuples`, `None` if never analysed).
    pub rows_estimate: Option<u64>,
    /// Table + indexes + TOAST.
    pub bytes: u64,
}

/// Structure of a database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PgCatalog {
    pub server_version: String,
    pub tables: Vec<PgTable>,
}

const RELATIONS: &str = "SELECT n.nspname, c.relname, c.relkind::text, \
            CASE WHEN c.reltuples < 0 THEN NULL ELSE c.reltuples::bigint END, \
            CASE WHEN c.relkind IN ('r','p','m') THEN pg_total_relation_size(c.oid) ELSE 0 END \
     FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace \
     WHERE c.relkind IN ('r','p','v','m') \
       AND n.nspname NOT IN ('pg_catalog', 'information_schema') \
       AND n.nspname NOT LIKE 'pg_toast%' AND n.nspname NOT LIKE 'pg_temp%' \
       AND NOT c.relispartition \
     ORDER BY n.nspname, c.relname";

/// Tables and views of `db` with their estimated rows and sizes.
pub async fn inspect(info: &PgConnInfo, db: &str) -> Result<PgCatalog> {
    let mut conn = connect(info, Some(db)).await?;
    let version = server_version(&mut conn, Duration::ZERO).await?;
    let rows = sqlx::query(RELATIONS)
        .fetch_all(&mut conn)
        .await
        .map_err(map_err)?;
    let _ = conn.close().await;
    let mut tables = Vec::with_capacity(rows.len());
    for r in &rows {
        let schema: String = r.try_get(0).map_err(map_err)?;
        let name: String = r.try_get(1).map_err(map_err)?;
        let kind: String = r.try_get(2).map_err(map_err)?;
        let rows: Option<i64> = r.try_get(3).map_err(map_err)?;
        let bytes: i64 = r.try_get(4).map_err(map_err)?;
        let view = kind == "v";
        tables.push(PgTable {
            name: display_name(&schema, &name),
            kind: if view {
                PgRelKind::View
            } else {
                PgRelKind::Table
            },
            rows_estimate: if view {
                None
            } else {
                rows.and_then(|r| u64::try_from(r).ok())
            },
            bytes: u64::try_from(bytes).unwrap_or(0),
        });
    }
    Ok(PgCatalog {
        server_version: version.server_version,
        tables,
    })
}

/// Estimated size of a dump: the size of the selected tables (all when `tables` is `None`).
pub async fn estimate(info: &PgConnInfo, db: &str, tables: Option<&[String]>) -> Result<u64> {
    let catalog = inspect(info, db).await?;
    Ok(catalog
        .tables
        .iter()
        .filter(|t| tables.is_none_or(|sel| sel.iter().any(|s| s == &t.name)))
        .map(|t| t.bytes)
        .sum())
}

/// `(schema, name, relkind)` of every relation of `db` (restores with a table filter).
pub(crate) async fn relations(conn: &mut PgConnection) -> Result<Vec<(String, String, String)>> {
    let rows = sqlx::query(RELATIONS)
        .fetch_all(&mut *conn)
        .await
        .map_err(map_err)?;
    rows.iter()
        .map(|r| {
            Ok((
                r.try_get(0).map_err(map_err)?,
                r.try_get(1).map_err(map_err)?,
                r.try_get(2).map_err(map_err)?,
            ))
        })
        .collect()
}

/// Classifies the standard error of `pg_dump`/`psql`.
pub(crate) fn classify_tool_error(tool: &str, stderr: &str) -> EngineError {
    let text = stderr.trim();
    let first = text
        .lines()
        .find(|l| l.contains("error") || l.contains("FATAL") || l.contains("ERROR"))
        .or_else(|| text.lines().next())
        .unwrap_or("failed without a message");
    let msg = format!("{tool}: {}", first.trim());
    let lower = text.to_lowercase();
    if lower.contains("password authentication failed")
        || lower.contains("no password supplied")
        || (lower.contains("role") && lower.contains("does not exist"))
        || lower.contains("no pg_hba.conf entry")
    {
        EngineError::Auth(msg)
    } else if lower.contains("permission denied") {
        EngineError::PermissionDenied(msg)
    } else if (lower.contains("database") && lower.contains("does not exist"))
        || (lower.contains("relation") && lower.contains("does not exist"))
    {
        EngineError::NotFound(msg)
    } else if lower.contains("server version mismatch")
        || lower.contains("aborting because of server version")
    {
        EngineError::InvalidInput(msg)
    } else if lower.contains("ssl") || lower.contains("certificate") {
        EngineError::Tls(msg)
    } else if lower.contains("timeout expired") || lower.contains("timed out") {
        EngineError::Timeout(msg)
    } else if lower.contains("could not connect")
        || lower.contains("connection refused")
        || lower.contains("server closed the connection")
        || lower.contains("could not translate host name")
        || lower.contains("connection to server")
    {
        EngineError::Network(msg)
    } else if lower.contains("deadlock detected") || lower.contains("could not obtain lock") {
        EngineError::Lock(msg)
    } else {
        EngineError::Protocol(msg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_quoting() {
        assert_eq!(split_table("orders"), ("public".into(), "orders".into()));
        assert_eq!(
            split_table("sales.orders"),
            ("sales".into(), "orders".into())
        );
        assert_eq!(display_name("public", "a"), "a");
        assert_eq!(display_name("s", "a"), "s.a");
        assert_eq!(quote_ident("we\"ird"), "\"we\"\"ird\"");
        assert_eq!(conninfo_dbname("a'b\\c=d"), "dbname='a\\'b\\\\c=d'");
    }

    #[test]
    fn the_password_only_travels_in_the_environment() {
        let mut info = PgConnInfo::new("h", 5432, "u", SecretString::from("hunter2"));
        assert!(!format!("{info:?}").contains("hunter2"));
        info.tls = PgTls::VerifyFull;
        let env = info.env(16);
        assert!(
            env.iter()
                .any(|(k, v)| *k == "PGPASSWORD" && v == "hunter2")
        );
        assert!(
            env.iter()
                .any(|(k, v)| *k == "PGSSLMODE" && v == "verify-full")
        );
        assert!(env.iter().any(|(k, _)| *k == "PGSSLROOTCERT"));
        assert!(!info.env(15).iter().any(|(k, _)| *k == "PGSSLROOTCERT"));
    }

    #[test]
    fn tool_errors_are_classified() {
        let c = |s| classify_tool_error("pg_dump", s);
        assert!(matches!(
            c(
                "pg_dump: error: connection to server at \"h\" failed: FATAL:  password authentication failed for user \"u\""
            ),
            EngineError::Auth(_)
        ));
        assert!(matches!(
            c(
                "pg_dump: error: connection to server failed: FATAL:  database \"nope\" does not exist"
            ),
            EngineError::NotFound(_)
        ));
        assert!(c("pg_dump: error: connection to server at \"127.0.0.1\", port 1 failed: Connection refused").is_transient());
        assert!(matches!(
            c("psql:<stdin>:12: ERROR:  syntax error at or near \"x\""),
            EngineError::Protocol(_)
        ));
    }

    #[tokio::test]
    async fn unreachable_server_is_transient() {
        let info = PgConnInfo::new("127.0.0.1", 1, "u", SecretString::from("p"));
        assert!(probe(&info).await.unwrap_err().is_transient());
    }
}
