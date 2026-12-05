//! PostgreSQL connector over `arka_engines::postgres` (SDD §11.2, ADR-007): inspection with
//! `sqlx`, dumps with `pg_dump` and restores with `psql`, directly or through an SSH tunnel.

use std::time::Duration;

use arka_application::dto::{DbEngine, TableKind};
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, DatabaseCreation,
    DatabaseDumper, DatabaseInfo, DatabaseRestorer, DbCatalog, DbRestoreStats, DumpStats,
    ResolvedAccess, TableDumpDetail, TableDumpStats, TableInfo, TransferContext,
};
use arka_domain::inventory::{Access, AccessKind, HostKeyFingerprint, TlsMode};
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, TableFilter, TableSelection};
use arka_engines::postgres::{
    self, PgConnInfo, PgDumpOptions, PgRelKind, PgRestoreMode, PgRestoreOptions, PgTls,
};
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite};

use super::compat::{FuturesRead, FuturesWrite};
use super::errors::{TransferSink, map_engine_error};
use super::mysql::with_timeout;
use super::sftp::HostKeyPolicy;
use super::tunnel::{DbEndpoint, db_endpoint};

/// `DatabaseDumper` + `DatabaseRestorer` + `AccessTester` for [`AccessKind::Postgres`].
#[derive(Debug, Clone, Copy)]
pub struct PostgresConnector {
    /// How `AccessTester::test` treats a key or certificate nobody confirmed: the access test
    /// stops before logging in to report it (TOFU); the health probe connects like a backup.
    test_keys: HostKeyPolicy,
}

impl Default for PostgresConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl PostgresConnector {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            test_keys: HostKeyPolicy::TrustOnFirstUse,
        }
    }

    /// The tester of the health probes: it connects exactly as a backup does (a key never
    /// confirmed is refused, an unpinned certificate keeps the connection of a backup).
    #[must_use]
    pub const fn for_health() -> Self {
        Self {
            test_keys: HostKeyPolicy::RequireTrusted,
        }
    }
}

/// Connection data of a resolved PostgreSQL access, straight to the server.
pub(crate) fn conn_info(conn: &ResolvedAccess) -> Result<PgConnInfo, ConnectorError> {
    let Access::Postgres {
        port,
        user,
        secret,
        tls,
        ..
    } = &conn.access
    else {
        return Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("not a PostgreSQL access: {}", conn.kind()),
        ));
    };
    let password = conn.secret(secret).cloned().ok_or_else(|| {
        ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("secret {secret} was not resolved"),
        )
    })?;
    let mut info = PgConnInfo::new(conn.host.to_string(), port.get(), user.as_str(), password);
    info.tls = match tls {
        TlsMode::Disabled => PgTls::Disable,
        TlsMode::Preferred => PgTls::Prefer,
        TlsMode::Required => PgTls::Require,
        TlsMode::VerifyIdentity => PgTls::VerifyFull,
    };
    Ok(info)
}

/// Connection data plus its tunnel or TLS pinning proxy (keep the endpoint alive while
/// connected). Through a tunnel the certificate is checked against its CA only (the name is
/// `127.0.0.1`).
pub(crate) async fn session(
    conn: &ResolvedAccess,
    policy: HostKeyPolicy,
) -> Result<(PgConnInfo, DbEndpoint), ConnectorError> {
    let mut info = conn_info(conn)?;
    let endpoint = db_endpoint(conn, info.port, policy).await?;
    if endpoint.is_local() {
        info.host.clone_from(&endpoint.host);
        info.port = endpoint.port;
    }
    if endpoint.tunnel.is_some() && info.tls == PgTls::VerifyFull {
        info.tls = PgTls::VerifyCa;
    }
    if endpoint.pin.is_some() {
        // The proxy verified the server; the loopback hop is TLS with its throwaway certificate
        // (libpq refuses SCRAM-SHA-256-PLUS over a connection it thinks is in clear).
        info.tls = PgTls::Loopback;
    }
    Ok((info, endpoint))
}

fn names(filter: &TableFilter) -> Option<Vec<String>> {
    match filter {
        TableFilter::All => None,
        TableFilter::Only(list) => Some(list.iter().map(ToString::to_string).collect()),
    }
}

pub(crate) fn dump_options(selection: &TableSelection) -> PgDumpOptions {
    PgDumpOptions {
        tables: names(selection.tables()),
        exclude_data: selection
            .exclude_data()
            .iter()
            .map(ToString::to_string)
            .collect(),
    }
}

fn millis(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

const fn trusted() -> HostKeyPolicy {
    HostKeyPolicy::RequireTrusted
}

#[async_trait]
impl DatabaseDumper for PostgresConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Postgres
    }

    async fn list_databases(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        let (info, _tunnel) = session(conn, trusted()).await?;
        let dbs = postgres::list_databases(&info)
            .await
            .map_err(map_engine_error)?;
        Ok(dbs
            .into_iter()
            .map(|d| DatabaseInfo {
                name: d.name,
                size: d.size_bytes.map(ByteSize::new),
                tables: None,
            })
            .collect())
    }

    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        let (info, _tunnel) = session(conn, trusted()).await?;
        let catalog = postgres::inspect(&info, db.as_str())
            .await
            .map_err(map_engine_error)?;
        Ok(DbCatalog {
            engine: DbEngine::Postgres,
            server_version: catalog.server_version,
            tables: catalog
                .tables
                .into_iter()
                .map(|t| TableInfo {
                    name: t.name,
                    kind: match t.kind {
                        PgRelKind::Table => TableKind::Table,
                        PgRelKind::View => TableKind::View,
                    },
                    rows: t.rows_estimate,
                    size: ByteSize::new(t.bytes),
                })
                .collect(),
        })
    }

    async fn estimate(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError> {
        let (info, _tunnel) = session(conn, trusted()).await?;
        let tables = names(selection.tables());
        postgres::estimate(&info, db.as_str(), tables.as_deref())
            .await
            .map(ByteSize::new)
            .map_err(map_engine_error)
    }

    async fn dump(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError> {
        ctx.check()?;
        let (info, tunnel) = session(conn, trusted()).await?;
        let mut writer = FuturesWrite(out);
        let stats = postgres::dump(
            &info,
            db.as_str(),
            &dump_options(selection),
            &mut writer,
            &TransferSink(ctx),
            &ctx.cancel,
        )
        .await
        .map_err(map_engine_error);
        tunnel.close().await;
        let stats = stats?;
        Ok(DumpStats {
            engine: DbEngine::Postgres,
            server_version: stats.server_version,
            tables: u32::try_from(stats.per_table.len()).unwrap_or(u32::MAX),
            rows: stats.total_rows,
            bytes: stats.total_bytes,
            per_table: stats
                .per_table
                .into_iter()
                .map(|t| TableDumpStats {
                    detail: TableDumpDetail {
                        schema: Some(postgres::split_table(&t.name).0),
                        ..TableDumpDetail::default()
                    },
                    name: t.name,
                    rows: t.rows,
                    bytes: t.bytes,
                })
                .collect(),
            objects: Vec::new(),
            warnings: Vec::new(),
        })
    }
}

#[async_trait]
impl AccessTester for PostgresConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Postgres
    }

    async fn test_tunnel(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        super::tunnel::test_tunnel(conn).await
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let (info, endpoint) = session(conn, self.test_keys).await?;
        let probe = with_timeout(conn.connect_timeout, "postgres", async {
            postgres::probe(&info).await.map_err(map_engine_error)
        })
        .await;
        let host_key = endpoint
            .host_key()
            .and_then(|k| HostKeyFingerprint::new(k).ok());
        endpoint.close().await;
        let probe = probe?;
        // Dumps need `pg_dump` on this computer: the test says which one will be used.
        let tool = match postgres::tools::find("pg_dump", Some(probe.server_major)).await {
            Ok(tool) => format!("pg_dump {}.{}", tool.major, tool.minor),
            Err(e) => {
                tracing::warn!(error = %e, "pg_dump is not usable");
                "pg_dump not found".to_owned()
            }
        };
        Ok(AccessTestReport {
            latency_ms: millis(probe.latency),
            server_version: Some(format!("PostgreSQL {} · {tool}", probe.server_version)),
            host_key,
            authenticated: true,
            jump: false,
        })
    }
}

#[async_trait]
impl DatabaseRestorer for PostgresConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Postgres
    }

    async fn database_exists(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError> {
        let (info, _tunnel) = session(conn, trusted()).await?;
        with_timeout(conn.connect_timeout, "postgres", async {
            postgres::database_exists(&info, db.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await
    }

    async fn restore_tracked(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        mode: &DbRestoreMode,
        tables: &TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError> {
        let (info, tunnel) = session(conn, trusted()).await?;
        let opts = PgRestoreOptions {
            mode: if mode.replaces() {
                PgRestoreMode::ReplaceExisting
            } else {
                PgRestoreMode::CreateNew
            },
            tables: names(tables),
        };
        let stats = postgres::restore(
            &info,
            db.as_str(),
            &opts,
            FuturesRead(sql),
            &TransferSink(ctx),
            &ctx.cancel,
            created.flag(),
        )
        .await
        .map_err(map_engine_error);
        tunnel.close().await;
        let stats = stats?;
        Ok(DbRestoreStats {
            statements: stats.statements,
            bytes: stats.bytes,
            tables: stats.tables,
            warnings: stats.warnings,
        })
    }

    async fn count_rows(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        let (info, _tunnel) = session(conn, trusted()).await?;
        postgres::count_rows(&info, db.as_str(), tables)
            .await
            .map_err(map_engine_error)
    }

    async fn drop_database(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<(), ConnectorError> {
        let (info, _tunnel) = session(conn, trusted()).await?;
        with_timeout(conn.connect_timeout, "postgres", async {
            postgres::drop_database(&info, db.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::{Host, Port, SecretRef, Username};
    use arka_domain::shared::ServerId;
    use arka_domain::tasks::TableName;
    use secrecy::{ExposeSecret, SecretString};

    use super::*;

    fn access(tls: TlsMode) -> Access {
        Access::Postgres {
            port: Port::new(5433).unwrap(),
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web/pg").unwrap(),
            tls,
            tunnel: None,
            certificate: None,
        }
    }

    fn resolved(access: Access, secrets: Vec<(SecretRef, SecretString)>) -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("db.example.com").unwrap(),
            access,
            Duration::from_secs(5),
            secrets,
        )
    }

    #[test]
    fn builds_connection_info_from_the_access() {
        let reference = SecretRef::new("arka/web/pg").unwrap();
        let conn = resolved(
            access(TlsMode::VerifyIdentity),
            vec![(reference, SecretString::from("pw"))],
        );
        let info = conn_info(&conn).unwrap();
        assert_eq!(
            (info.host.as_str(), info.port, info.user.as_str()),
            ("db.example.com", 5433, "backup")
        );
        assert_eq!(info.password.expose_secret(), "pw");
        assert_eq!(info.tls, PgTls::VerifyFull);
        assert_eq!(
            conn_info(&resolved(access(TlsMode::Disabled), vec![]))
                .unwrap_err()
                .kind,
            ConnectorErrorKind::InvalidInput
        );
        assert_eq!(
            conn_info(&resolved(Access::local(), vec![]))
                .unwrap_err()
                .kind,
            ConnectorErrorKind::InvalidInput
        );
    }

    #[test]
    fn selection_becomes_dump_options() {
        let orders = TableName::new("orders").unwrap();
        let logs = TableName::new("logs").unwrap();
        let selection =
            TableSelection::new(TableFilter::Only(vec![orders, logs.clone()]), vec![logs]).unwrap();
        let opts = dump_options(&selection);
        assert_eq!(opts.tables, Some(vec!["orders".into(), "logs".into()]));
        assert_eq!(opts.exclude_data, vec!["logs".to_owned()]);
        assert_eq!(dump_options(&TableSelection::all()).tables, None);
    }

    #[tokio::test]
    async fn unreachable_server_is_a_transient_error() {
        let reference = SecretRef::new("arka/web/pg").unwrap();
        let conn = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            Access::Postgres {
                port: Port::new(1).unwrap(),
                user: Username::new("u").unwrap(),
                secret: reference.clone(),
                tls: TlsMode::Disabled,
                tunnel: None,
                certificate: None,
            },
            Duration::from_secs(5),
            vec![(reference, SecretString::from("p"))],
        );
        let err = PostgresConnector::new().test(&conn).await.unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }
}
