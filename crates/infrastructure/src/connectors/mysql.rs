//! MySQL / MariaDB connector over the native dumper of `arka-engines` (SDD §11.3).

use std::time::Duration;

use arka_application::dto::{DbEngine, TableKind};
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, DatabaseDumper,
    DatabaseInfo, DbCatalog, DbObjectStats, DumpStats, ResolvedAccess, TableDumpDetail,
    TableDumpStats, TableInfo, TransferContext,
};
use arka_domain::inventory::{Access, AccessKind, HostKeyFingerprint, TlsMode};
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, TableFilter, TableSelection};
use arka_engines::mysql_dump::{self, DumpOptions, MySqlConnInfo};
use async_trait::async_trait;
use futures::io::AsyncWrite;

use super::compat::FuturesWrite;
use super::errors::{TransferSink, map_engine_error};
use super::sftp::HostKeyPolicy;
use super::tunnel::{DbEndpoint, db_endpoint};

/// `DatabaseDumper` + `AccessTester` for [`AccessKind::MySql`].
#[derive(Debug, Clone, Copy)]
pub struct MySqlConnector {
    /// How `AccessTester::test` treats a key or certificate nobody confirmed: the access test
    /// stops before logging in to report it (TOFU); the health probe connects like a backup.
    test_keys: HostKeyPolicy,
}

impl Default for MySqlConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl MySqlConnector {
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

/// Connection data of a resolved MySQL access, straight to the server (see [`session`] for
/// the tunnel).
pub(crate) fn conn_info(conn: &ResolvedAccess) -> Result<MySqlConnInfo, ConnectorError> {
    let Access::MySql {
        port,
        user,
        secret,
        tls,
        ..
    } = &conn.access
    else {
        return Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("not a MySQL access: {}", conn.kind()),
        ));
    };
    let password = conn.secret(secret).cloned().ok_or_else(|| {
        ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("secret {secret} was not resolved"),
        )
    })?;
    let mut info = MySqlConnInfo::new(conn.host.to_string(), port.get(), user.as_str(), password);
    info.tls = match tls {
        TlsMode::Disabled => mysql_dump::TlsMode::Disabled,
        TlsMode::Preferred => mysql_dump::TlsMode::Preferred,
        TlsMode::Required => mysql_dump::TlsMode::Required,
        TlsMode::VerifyIdentity => mysql_dump::TlsMode::VerifyFull,
    };
    Ok(info)
}

/// Connection data plus the tunnel or TLS pinning proxy that carries it: through either the
/// server is `127.0.0.1:<local port>`. Through a tunnel a certificate is checked against its
/// CA only (its name is not `127.0.0.1`). Keep the endpoint alive while connected.
pub(crate) async fn session(
    conn: &ResolvedAccess,
    policy: HostKeyPolicy,
) -> Result<(MySqlConnInfo, DbEndpoint), ConnectorError> {
    let mut info = conn_info(conn)?;
    let endpoint = db_endpoint(conn, info.port, policy).await?;
    if endpoint.is_local() {
        info.host.clone_from(&endpoint.host);
        info.port = endpoint.port;
    }
    if endpoint.tunnel.is_some() && info.tls == mysql_dump::TlsMode::VerifyFull {
        info.tls = mysql_dump::TlsMode::VerifyCa;
    }
    if endpoint.pin.is_some() {
        // The proxy verified the server; the loopback hop is TLS with a throwaway certificate
        // (never clear text, so `caching_sha2_password` keeps working).
        info.tls = mysql_dump::TlsMode::Required;
    }
    Ok((info, endpoint))
}

/// What to dump, from the plan's table selection. Routines, triggers and events are always
/// included (the plan has no option for them): a view that calls a stored function, or a
/// trigger that keeps data consistent, must come back with a restore.
pub(crate) fn dump_options(selection: &TableSelection) -> DumpOptions {
    DumpOptions {
        tables: match selection.tables() {
            TableFilter::All => None,
            TableFilter::Only(list) => Some(list.iter().map(ToString::to_string).collect()),
        },
        exclude_data: selection
            .exclude_data()
            .iter()
            .map(ToString::to_string)
            .collect(),
        ..DumpOptions::default()
    }
}

fn millis(d: Duration) -> u32 {
    u32::try_from(d.as_millis()).unwrap_or(u32::MAX)
}

/// Runs `fut` with the access' connect timeout.
pub(crate) async fn with_timeout<T>(
    timeout: Duration,
    what: &str,
    fut: impl Future<Output = Result<T, ConnectorError>>,
) -> Result<T, ConnectorError> {
    if timeout.is_zero() {
        return fut.await;
    }
    tokio::time::timeout(timeout, fut)
        .await
        .unwrap_or_else(|_| {
            Err(ConnectorError::new(
                ConnectorErrorKind::Timeout,
                format!("{what}: no answer after {}s", timeout.as_secs()),
            ))
        })
}

#[async_trait]
impl DatabaseDumper for MySqlConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::MySql
    }

    async fn list_databases(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        let dbs = mysql_dump::list_databases(&info)
            .await
            .map_err(map_engine_error)?;
        Ok(dbs
            .into_iter()
            .map(|d| DatabaseInfo {
                name: d.name,
                size: Some(ByteSize::new(d.size_bytes)),
                tables: Some(d.table_count),
            })
            .collect())
    }

    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        let catalog = mysql_dump::inspect(&info, db.as_str())
            .await
            .map_err(map_engine_error)?;
        Ok(DbCatalog {
            engine: DbEngine::Mysql,
            server_version: catalog.server_version,
            tables: catalog
                .tables
                .into_iter()
                .map(|t| {
                    let view = t.kind == mysql_dump::TableKind::View;
                    TableInfo {
                        name: t.name,
                        kind: if view {
                            TableKind::View
                        } else {
                            TableKind::Table
                        },
                        rows: (!view).then_some(t.rows_estimate),
                        size: ByteSize::new(t.data_bytes),
                    }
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
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        mysql_dump::estimate(&info, db.as_str(), &dump_options(selection))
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
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        let mut writer = FuturesWrite(out);
        let stats = mysql_dump::dump(
            &info,
            db.as_str(),
            &dump_options(selection),
            &mut writer,
            &TransferSink(ctx),
            &ctx.cancel,
        )
        .await
        .map_err(map_engine_error)?;
        Ok(DumpStats {
            engine: DbEngine::Mysql,
            server_version: stats.server_version,
            tables: u32::try_from(stats.per_table.len()).unwrap_or(u32::MAX),
            rows: stats.total_rows,
            bytes: stats.total_bytes,
            per_table: stats
                .per_table
                .into_iter()
                .map(|t| TableDumpStats {
                    detail: TableDumpDetail {
                        schema: Some(db.as_str().to_owned()),
                        engine: t.engine,
                        collation: t.collation,
                        data_bytes: Some(t.data_bytes),
                        index_bytes: Some(t.index_bytes),
                        sha256: Some(t.sha256).filter(|h| !h.is_empty()),
                        create_sql: Some(t.create_sql).filter(|c| !c.is_empty()),
                    },
                    name: t.name,
                    rows: t.rows,
                    bytes: t.bytes,
                })
                .collect(),
            objects: stats
                .objects
                .into_iter()
                .map(|o| DbObjectStats {
                    kind: o.kind,
                    name: o.name,
                    definition_sha256: Some(o.definition_sha256),
                    definer: o.definer,
                })
                .collect(),
            warnings: Vec::new(),
        })
    }
}

#[async_trait]
impl AccessTester for MySqlConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::MySql
    }

    async fn test_tunnel(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        super::tunnel::test_tunnel(conn).await
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let (info, endpoint) = session(conn, self.test_keys).await?;
        let probe = with_timeout(conn.connect_timeout, "mysql", async {
            mysql_dump::probe(&info).await.map_err(map_engine_error)
        })
        .await?;
        let host_key = endpoint
            .host_key()
            .and_then(|k| HostKeyFingerprint::new(k).ok());
        endpoint.close().await;
        Ok(AccessTestReport {
            latency_ms: millis(probe.latency),
            server_version: Some(probe.server_version),
            host_key,
            authenticated: true,
            jump: false,
        })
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
        Access::MySql {
            port: Port::new(3307).unwrap(),
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web/mysql").unwrap(),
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
        let reference = SecretRef::new("arka/web/mysql").unwrap();
        let conn = resolved(
            access(TlsMode::VerifyIdentity),
            vec![(reference, SecretString::from("pw"))],
        );
        let info = conn_info(&conn).unwrap();
        assert_eq!(info.host, "db.example.com");
        assert_eq!(info.port, 3307);
        assert_eq!(info.user, "backup");
        assert_eq!(info.password.expose_secret(), "pw");
        assert_eq!(info.tls, mysql_dump::TlsMode::VerifyFull);
    }

    #[test]
    fn a_missing_secret_is_invalid_input() {
        let err = conn_info(&resolved(access(TlsMode::Preferred), vec![])).unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::InvalidInput);
        let err = conn_info(&resolved(Access::local(), vec![])).unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::InvalidInput);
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

    /// The adapter used to leave routines and events out: a view that calls a stored
    /// function could not be restored.
    #[test]
    fn database_tasks_dump_routines_triggers_and_events() {
        let opts = dump_options(&TableSelection::all());
        assert!(opts.include_routines && opts.include_triggers && opts.include_events);
        assert!(opts.include_views);
    }

    #[tokio::test]
    async fn unreachable_server_is_a_transient_error() {
        let reference = SecretRef::new("arka/web/mysql").unwrap();
        let conn = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            Access::MySql {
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
        let err = MySqlConnector::new().test(&conn).await.unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }
}
