//! MongoDB connector over `arka_engines::mongo` (RF-56, SDD §11.7): inspection with the wire
//! client, dumps with `mongodump --archive --gzip` and restores with `mongorestore`, directly
//! (optional TLS) or through an SSH tunnel.
//!
//! A plan of one database dumps it alone (`--db`); the source `*` (every database) dumps the
//! whole instance and, on a replica set, adds `--oplog` for a consistent point in time.

use arka_application::dto::{DbEngine, TableKind};
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, DatabaseCreation,
    DatabaseDumper, DatabaseInfo, DatabaseRestorer, DbCatalog, DbObjectStats, DbRestoreStats,
    DumpStats, ResolvedAccess, TableDumpDetail, TableDumpStats, TableInfo, TransferContext,
};
use arka_domain::inventory::{Access, AccessKind, HostKeyFingerprint, TlsMode};
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, TableFilter, TableSelection};
use arka_engines::mongo::{
    self, ALL_DATABASES, MongoClient, MongoConnInfo, MongoDumpOptions, MongoRestoreMode,
    MongoRestoreOptions, MongoTls,
};
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite};

use super::compat::{FuturesRead, FuturesWrite};
use super::errors::{TransferSink, map_engine_error};
use super::mysql::with_timeout;
use super::sftp::HostKeyPolicy;
use super::tunnel::{DbEndpoint, db_endpoint};

/// `DatabaseDumper` + `DatabaseRestorer` + `AccessTester` for [`AccessKind::Mongo`].
#[derive(Debug, Clone, Copy)]
pub struct MongoConnector {
    /// How `AccessTester::test` treats a key or certificate nobody confirmed: the access test
    /// stops before logging in to report it (TOFU); the health probe connects like a backup.
    test_keys: HostKeyPolicy,
}

impl Default for MongoConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl MongoConnector {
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

/// Connection data of a resolved MongoDB access, straight to the server.
pub(crate) fn conn_info(conn: &ResolvedAccess) -> Result<MongoConnInfo, ConnectorError> {
    let Access::Mongo {
        port,
        user,
        secret,
        tls,
        auth_source,
        ..
    } = &conn.access
    else {
        return Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("not a MongoDB access: {}", conn.kind()),
        ));
    };
    let password = conn.secret(secret).cloned().ok_or_else(|| {
        ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("secret {secret} was not resolved"),
        )
    })?;
    let mut info = MongoConnInfo::new(conn.host.to_string(), port.get(), user.as_str(), password);
    info.auth_source = auth_source.as_str().to_owned();
    info.connect_timeout = conn.connect_timeout;
    info.tls = match tls {
        TlsMode::Disabled | TlsMode::Preferred => MongoTls::Disabled,
        TlsMode::Required => MongoTls::Insecure,
        TlsMode::VerifyIdentity => MongoTls::Verify,
    };
    Ok(info)
}

/// Connection data plus its tunnel or TLS pinning proxy (keep the endpoint alive while
/// connected). Through a tunnel the certificate cannot match `127.0.0.1`: it is not checked.
pub(crate) async fn session(
    conn: &ResolvedAccess,
    policy: HostKeyPolicy,
) -> Result<(MongoConnInfo, DbEndpoint), ConnectorError> {
    let mut info = conn_info(conn)?;
    let endpoint = db_endpoint(conn, info.port, policy).await?;
    if endpoint.is_local() {
        info.host.clone_from(&endpoint.host);
        info.port = endpoint.port;
    }
    if endpoint.tunnel.is_some() && info.tls == MongoTls::Verify {
        info.tls = MongoTls::Insecure;
    }
    if endpoint.pin.is_some() {
        // The proxy verified the server: the loopback hop is plain.
        info.tls = MongoTls::Disabled;
    }
    Ok((info, endpoint))
}

async fn client(info: &MongoConnInfo) -> Result<MongoClient, ConnectorError> {
    mongo::connect(info).await.map_err(map_engine_error)
}

const fn trusted() -> HostKeyPolicy {
    HostKeyPolicy::RequireTrusted
}

/// Collections left out of a selection (`--excludeCollection`), given every collection.
pub(crate) fn excluded(selection: &TableSelection, all: &[String]) -> Vec<String> {
    match selection.tables() {
        TableFilter::All => Vec::new(),
        TableFilter::Only(list) => all
            .iter()
            .filter(|c| !list.iter().any(|t| t.as_str() == c.as_str()))
            .cloned()
            .collect(),
    }
}

fn kind_of(raw: &str) -> TableKind {
    if raw == "view" {
        TableKind::View
    } else {
        TableKind::Collection
    }
}

#[async_trait]
impl DatabaseDumper for MongoConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Mongo
    }

    fn dump_file_name(&self, db: &DbName) -> String {
        if db.as_str() == ALL_DATABASES {
            "all.archive.gz".to_owned()
        } else {
            format!("{db}.archive.gz")
        }
    }

    async fn list_databases(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        let (info, tunnel) = session(conn, trusted()).await?;
        let result = async {
            let mut c = client(&info).await?;
            let dbs = mongo::list_databases(&mut c)
                .await
                .map_err(map_engine_error)?;
            let total: u64 = dbs.iter().filter_map(|d| d.size_bytes).sum();
            let mut out: Vec<DatabaseInfo> = vec![DatabaseInfo {
                name: ALL_DATABASES.to_owned(),
                size: Some(ByteSize::new(total)),
                tables: None,
            }];
            out.extend(dbs.into_iter().map(|d| DatabaseInfo {
                name: d.name,
                size: d.size_bytes.map(ByteSize::new),
                tables: None,
            }));
            Ok(out)
        }
        .await;
        tunnel.close().await;
        result
    }

    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        let (info, tunnel) = session(conn, trusted()).await?;
        let result = async {
            let mut c = client(&info).await?;
            let server = mongo::server_info(&mut c).await.map_err(map_engine_error)?;
            let tables = if db.as_str() == ALL_DATABASES {
                Vec::new()
            } else {
                mongo::list_collections(&mut c, db.as_str())
                    .await
                    .map_err(map_engine_error)?
                    .into_iter()
                    .map(|col| TableInfo {
                        kind: kind_of(&col.kind),
                        rows: col.documents,
                        size: ByteSize::new(
                            col.storage_bytes
                                .or(col.size_bytes)
                                .unwrap_or(0)
                                .saturating_add(col.index_bytes.unwrap_or(0)),
                        ),
                        name: col.name,
                    })
                    .collect()
            };
            Ok(DbCatalog {
                engine: DbEngine::Mongodb,
                server_version: server.version,
                tables,
            })
        }
        .await;
        tunnel.close().await;
        result
    }

    async fn estimate(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError> {
        let (info, tunnel) = session(conn, trusted()).await?;
        let result = async {
            let mut c = client(&info).await?;
            let bytes: u64 = if db.as_str() == ALL_DATABASES {
                mongo::list_databases(&mut c)
                    .await
                    .map_err(map_engine_error)?
                    .iter()
                    .filter_map(|d| d.size_bytes)
                    .sum()
            } else {
                mongo::list_collections(&mut c, db.as_str())
                    .await
                    .map_err(map_engine_error)?
                    .iter()
                    .filter(|col| selection.includes_name(&col.name))
                    .filter_map(|col| col.size_bytes)
                    .sum()
            };
            Ok(ByteSize::new(bytes))
        }
        .await;
        tunnel.close().await;
        result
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
        let result = async {
            let mut c = client(&info).await?;
            let server = mongo::server_info(&mut c).await.map_err(map_engine_error)?;
            let whole = db.as_str() == ALL_DATABASES;
            let exclude = if whole {
                Vec::new()
            } else {
                let all: Vec<String> = mongo::list_collections(&mut c, db.as_str())
                    .await
                    .map_err(map_engine_error)?
                    .into_iter()
                    .map(|col| col.name)
                    .collect();
                excluded(selection, &all)
            };
            drop(c);
            // `--oplog` only exists for whole-instance dumps of a replica set.
            let oplog = whole && server.replica_set.is_some();
            if server.replica_set.is_some() && !whole {
                tracing::info!(
                    db = %db,
                    "replica set: mongodump refuses --oplog with --db; the database is dumped without it"
                );
            }
            let mut writer = FuturesWrite(out);
            let stats = mongo::dump(
                &info,
                &MongoDumpOptions {
                    database: db.as_str().to_owned(),
                    exclude_collections: exclude,
                    oplog,
                },
                &mut writer,
                &TransferSink(ctx),
                &ctx.cancel,
            )
            .await
            .map_err(map_engine_error)?;
            Ok(dump_stats(stats))
        }
        .await;
        tunnel.close().await;
        result
    }
}

/// The statistics of the version (collections as tables, documents as rows).
fn dump_stats(stats: mongo::MongoDumpStats) -> DumpStats {
    let rows = stats.collections.iter().filter_map(|c| c.documents).sum();
    let per_table: Vec<TableDumpStats> = stats
        .collections
        .iter()
        .map(|c| TableDumpStats {
            name: c.name.clone(),
            rows: c.documents.unwrap_or(0),
            bytes: c.size_bytes.unwrap_or(0),
            detail: TableDumpDetail {
                engine: Some(c.kind.clone()),
                data_bytes: c.storage_bytes.or(c.size_bytes),
                index_bytes: c.index_bytes,
                ..TableDumpDetail::default()
            },
        })
        .collect();
    let mut objects = Vec::new();
    if stats.oplog {
        objects.push(DbObjectStats {
            kind: "oplog".to_owned(),
            name: "oplog.rs".to_owned(),
            ..DbObjectStats::default()
        });
    }
    let server_version = match &stats.server.replica_set {
        Some(set) => format!("{} (replica set {set})", stats.server.version),
        None => stats.server.version.clone(),
    };
    DumpStats {
        engine: DbEngine::Mongodb,
        server_version,
        tables: u32::try_from(per_table.len()).unwrap_or(u32::MAX),
        rows,
        bytes: stats.bytes,
        per_table,
        objects,
        warnings: Vec::new(),
    }
}

#[async_trait]
impl AccessTester for MongoConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Mongo
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let started = std::time::Instant::now();
        let (info, endpoint) = session(conn, self.test_keys).await?;
        let probe = with_timeout(conn.connect_timeout, "mongodb", async {
            let mut c = client(&info).await?;
            mongo::server_info(&mut c).await.map_err(map_engine_error)
        })
        .await;
        let host_key = endpoint
            .host_key()
            .and_then(|k| HostKeyFingerprint::new(k).ok());
        endpoint.close().await;
        let server = probe?;
        // Dumps need `mongodump` on this computer: the test says which one will be used.
        let tool = match arka_engines::cli_tools::find(&arka_engines::cli_tools::MONGODUMP).await {
            Ok(tool) => tool.version_text,
            Err(e) => {
                tracing::warn!(error = %e, "mongodump is not usable");
                "mongodump not found".to_owned()
            }
        };
        let set = server
            .replica_set
            .map(|s| format!(" · replica set {s}"))
            .unwrap_or_default();
        Ok(AccessTestReport {
            latency_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
            server_version: Some(format!("MongoDB {}{set} · {tool}", server.version)),
            host_key,
            authenticated: true,
            jump: false,
        })
    }
}

#[async_trait]
impl DatabaseRestorer for MongoConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Mongo
    }

    async fn database_exists(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError> {
        if db.as_str() == ALL_DATABASES {
            return Ok(true);
        }
        let (info, tunnel) = session(conn, trusted()).await?;
        let result = with_timeout(conn.connect_timeout, "mongodb", async {
            let mut c = client(&info).await?;
            mongo::database_exists(&mut c, db.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await;
        tunnel.close().await;
        result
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
        if db.as_str() == ALL_DATABASES && !mode.replaces() {
            return Err(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                "a copy of the whole instance can only replace it",
            ));
        }
        let (info, tunnel) = session(conn, trusted()).await?;
        let opts = MongoRestoreOptions {
            target: db.as_str().to_owned(),
            mode: if mode.replaces() {
                MongoRestoreMode::Replace
            } else {
                MongoRestoreMode::CreateNew
            },
            collections: match tables {
                TableFilter::All => None,
                TableFilter::Only(list) => Some(list.iter().map(ToString::to_string).collect()),
            },
        };
        let mut reader = FuturesRead(sql);
        let stats = async {
            if !mode.replaces() {
                // MongoDB has no `CREATE DATABASE`: a name someone took since `Preparing` is
                // refused here, so a failed restore never drops their data.
                let mut c = client(&info).await?;
                if mongo::database_exists(&mut c, db.as_str())
                    .await
                    .map_err(map_engine_error)?
                {
                    return Err(ConnectorError::new(
                        ConnectorErrorKind::Conflict,
                        format!("the database {db} already exists"),
                    ));
                }
            }
            mongo::restore(
                &info,
                &opts,
                &mut reader,
                &TransferSink(ctx),
                &ctx.cancel,
                created.flag(),
            )
            .await
            .map_err(map_engine_error)
        }
        .await;
        tunnel.close().await;
        let stats = stats?;
        // Validation counts the collections of the version that were restored.
        let restored = match tables {
            TableFilter::All => Vec::new(),
            TableFilter::Only(list) => list.iter().map(ToString::to_string).collect(),
        };
        Ok(DbRestoreStats {
            statements: stats.documents,
            bytes: stats.bytes,
            tables: restored,
            warnings: stats.warnings,
        })
    }

    async fn count_rows(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        if db.as_str() == ALL_DATABASES {
            return Ok(Vec::new());
        }
        let (info, tunnel) = session(conn, trusted()).await?;
        let result = async {
            let mut c = client(&info).await?;
            let names: Vec<String> = if tables.is_empty() {
                mongo::list_collections(&mut c, db.as_str())
                    .await
                    .map_err(map_engine_error)?
                    .into_iter()
                    .filter(|col| col.kind == "collection")
                    .map(|col| col.name)
                    .collect()
            } else {
                tables.to_vec()
            };
            let mut out = Vec::with_capacity(names.len());
            for name in names {
                let n = mongo::count_documents(&mut c, db.as_str(), &name)
                    .await
                    .map_err(map_engine_error)?;
                out.push((name, n));
            }
            Ok(out)
        }
        .await;
        tunnel.close().await;
        result
    }

    async fn drop_database(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<(), ConnectorError> {
        if db.as_str() == ALL_DATABASES {
            return Err(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                "the whole instance is never dropped",
            ));
        }
        let (info, tunnel) = session(conn, trusted()).await?;
        let result = with_timeout(conn.connect_timeout, "mongodb", async {
            let mut c = client(&info).await?;
            mongo::drop_database(&mut c, db.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await;
        tunnel.close().await;
        result
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use arka_domain::inventory::{Host, Port, SecretRef, Username};
    use arka_domain::shared::ServerId;
    use arka_domain::tasks::TableName;
    use secrecy::{ExposeSecret, SecretString};

    use super::*;

    fn access(tls: TlsMode) -> Access {
        Access::Mongo {
            port: Port::MONGO,
            user: Username::new("backup").unwrap(),
            secret: SecretRef::new("arka/web/mongo").unwrap(),
            tls,
            tunnel: None,
            auth_source: DbName::new("admin").unwrap(),
            certificate: None,
        }
    }

    fn resolved(access: Access, secrets: Vec<(SecretRef, SecretString)>) -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            access,
            Duration::from_secs(5),
            secrets,
        )
    }

    #[test]
    fn builds_connection_info_from_the_access() {
        let reference = SecretRef::new("arka/web/mongo").unwrap();
        let conn = resolved(
            access(TlsMode::Required),
            vec![(reference, SecretString::from("pw"))],
        );
        let info = conn_info(&conn).unwrap();
        assert_eq!((info.port, info.user.as_str()), (27017, "backup"));
        assert_eq!(info.password.expose_secret(), "pw");
        assert_eq!(info.tls, MongoTls::Insecure);
        assert_eq!(info.auth_source, "admin");
        assert_eq!(
            conn_info(&resolved(access(TlsMode::Disabled), vec![]))
                .unwrap_err()
                .kind,
            ConnectorErrorKind::InvalidInput
        );
    }

    #[test]
    fn a_selection_excludes_the_other_collections() {
        let all = vec!["orders".to_owned(), "users".to_owned(), "logs".to_owned()];
        let only = TableSelection::new(
            TableFilter::Only(vec![TableName::new("orders").unwrap()]),
            vec![],
        )
        .unwrap();
        assert_eq!(excluded(&only, &all), vec!["users", "logs"]);
        assert!(excluded(&TableSelection::all(), &all).is_empty());
        assert_eq!(
            MongoConnector::new().dump_file_name(&DbName::new("shop").unwrap()),
            "shop.archive.gz"
        );
    }

    #[tokio::test]
    async fn unreachable_server_is_a_transient_error() {
        let reference = SecretRef::new("arka/web/mongo").unwrap();
        let mut a = access(TlsMode::Disabled);
        if let Access::Mongo { port, .. } = &mut a {
            *port = Port::new(1).unwrap();
        }
        let conn = resolved(a, vec![(reference, SecretString::from("p"))]);
        let err = MongoConnector::new().test(&conn).await.unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }
}
