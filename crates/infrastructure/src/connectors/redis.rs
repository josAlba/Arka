//! Redis connector over `arka_engines::redis` (RF-57, SDD §11.7).
//!
//! - **Through SSH** (the SFTP login of the server, `RedisCopy::Ssh`): an SSH tunnel to
//!   `127.0.0.1:<port>` of the server for `BGSAVE` / `LASTSAVE` / `CONFIG GET`, and the copy
//!   of `dump.rdb` by SFTP. Only to a trusted host key.
//! - **Over the network** (`RedisCopy::Network`): `redis-cli --rdb`.
//!
//! The source is always the whole RDB (every logical database): its name is `redis` and its
//! "tables" are the logical databases (`db0`, `db1`…) with their keys.
//!
//! A restore is **guided**: the RDB is uploaded next to the live one (`<dbfilename>.arka-restore`,
//! atomic write) and the result says how to stop Redis, replace the file and start it again.
//! Arka never restarts a service.

use std::sync::Arc;
use std::time::Duration;

use arka_application::dto::{DbEngine, TableKind};
use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, DatabaseCreation,
    DatabaseDumper, DatabaseInfo, DatabaseRestorer, DbCatalog, DbRestoreStats, DumpStats,
    EntryMeta, FileSource, FileWriter, ResolvedAccess, TableDumpDetail, TableDumpStats, TableInfo,
    TransferContext,
};
use arka_domain::inventory::{
    Access, AccessKind, HostKeyFingerprint, RedisCopy, SshTunnel as TunnelConfig,
};
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{DbName, RemotePath, TableFilter, TableSelection};
use arka_engines::redis::{self, RedisConnInfo, RedisInfo, RespClient};
use arka_engines::ssh_tunnel;
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite};

use super::compat::{FuturesRead, FuturesWrite};
use super::errors::{TransferSink, map_engine_error};
use super::mysql::with_timeout;
use super::sftp::{HostKeyPolicy, SftpConnector};
use super::tunnel::tunnel_info;

/// The name of a Redis source (the whole RDB).
pub const REDIS_SOURCE: &str = "redis";
/// Suffix of the RDB uploaded by a restore, next to the live one.
pub const RESTORE_SUFFIX: &str = ".arka-restore";
/// Longest wait for `BGSAVE`.
const BGSAVE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const BGSAVE_POLL: Duration = Duration::from_millis(500);

/// `DatabaseDumper` + `DatabaseRestorer` + `AccessTester` for [`AccessKind::Redis`].
#[derive(Clone)]
pub struct RedisConnector {
    sftp: Arc<SftpConnector>,
    bgsave_timeout: Duration,
}

impl Default for RedisConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl RedisConnector {
    #[must_use]
    pub fn new() -> Self {
        Self {
            sftp: Arc::new(SftpConnector::new()),
            bgsave_timeout: BGSAVE_TIMEOUT,
        }
    }

    /// Another wait for `BGSAVE` (tests).
    #[must_use]
    pub const fn with_bgsave_timeout(mut self, timeout: Duration) -> Self {
        self.bgsave_timeout = timeout;
        self
    }
}

struct RedisAccess<'a> {
    port: u16,
    user: Option<String>,
    password: Option<secrecy::SecretString>,
    copy: &'a RedisCopy,
}

fn redis_access(conn: &ResolvedAccess) -> Result<RedisAccess<'_>, ConnectorError> {
    let Access::Redis {
        port,
        user,
        secret,
        copy,
    } = &conn.access
    else {
        return Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("not a Redis access: {}", conn.kind()),
        ));
    };
    let password = secret
        .as_ref()
        .map(|r| {
            conn.secret(r).cloned().ok_or_else(|| {
                ConnectorError::new(
                    ConnectorErrorKind::InvalidInput,
                    format!("secret {r} was not resolved"),
                )
            })
        })
        .transpose()?;
    Ok(RedisAccess {
        port: port.get(),
        user: user.as_ref().map(|u| u.as_str().to_owned()),
        password,
        copy,
    })
}

/// The SFTP access of a Redis access copied through SSH.
pub(crate) fn sftp_access(conn: &ResolvedAccess) -> Result<ResolvedAccess, ConnectorError> {
    match &conn.access {
        Access::Redis {
            copy:
                RedisCopy::Ssh {
                    port,
                    user,
                    auth,
                    host_key,
                },
            ..
        } => Ok(conn.clone().with_access(Access::Sftp {
            port: *port,
            user: user.clone(),
            auth: auth.clone(),
            host_key: host_key.clone(),
            jump: None,
        })),
        Access::Redis {
            copy: RedisCopy::SftpCredentials,
            ..
        } => Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            "the SFTP login of the Redis access must be resolved (Server::effective_access)",
        )),
        _ => Err(ConnectorError::new(
            ConnectorErrorKind::Unsupported,
            "Redis without SSH: the RDB cannot be read or written on the server",
        )),
    }
}

/// A RESP connection, through its tunnel when Redis is copied over SSH (keep the tunnel
/// alive while connected).
async fn connect(
    conn: &ResolvedAccess,
    policy: HostKeyPolicy,
) -> Result<(RespClient, Option<ssh_tunnel::SshTunnel>), ConnectorError> {
    let a = redis_access(conn)?;
    let (host, port, tunnel) = match a.copy {
        RedisCopy::Network => (conn.host.to_string(), a.port, None),
        RedisCopy::Ssh {
            port,
            user,
            auth,
            host_key,
        } => {
            let config = TunnelConfig::new(
                conn.host.clone(),
                *port,
                user.clone(),
                auth.clone(),
                host_key.clone(),
            );
            let info = tunnel_info(conn, &config, policy)?;
            let open = with_timeout(conn.connect_timeout, "ssh tunnel", async {
                ssh_tunnel::open(&info, "127.0.0.1", a.port)
                    .await
                    .map_err(map_engine_error)
            })
            .await?;
            ("127.0.0.1".to_owned(), open.local_port(), Some(open))
        }
        RedisCopy::SftpCredentials => {
            return Err(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                "the SFTP login of the Redis access must be resolved",
            ));
        }
    };
    let client = RespClient::connect(
        &host,
        port,
        a.user.as_deref(),
        a.password.as_ref(),
        conn.connect_timeout,
    )
    .await
    .map_err(map_engine_error)?;
    Ok((client, tunnel))
}

async fn close(tunnel: Option<ssh_tunnel::SshTunnel>) {
    if let Some(t) = tunnel {
        t.close().await;
    }
}

fn keyspace_tables(info: &RedisInfo) -> Vec<TableInfo> {
    info.keyspace
        .iter()
        .map(|(db, keys)| TableInfo {
            name: db.clone(),
            kind: TableKind::Collection,
            rows: Some(*keys),
            size: ByteSize::new(0),
        })
        .collect()
}

fn check_source(db: &DbName) -> Result<(), ConnectorError> {
    if db.as_str() == REDIS_SOURCE {
        Ok(())
    } else {
        Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("a Redis source is `{REDIS_SOURCE}` (the whole RDB), not `{db}`"),
        ))
    }
}

#[async_trait]
impl DatabaseDumper for RedisConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Redis
    }

    fn dump_file_name(&self, _db: &DbName) -> String {
        "dump.rdb".to_owned()
    }

    async fn list_databases(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        let (mut client, tunnel) = connect(conn, HostKeyPolicy::RequireTrusted).await?;
        let info = redis::server_info(&mut client)
            .await
            .map_err(map_engine_error);
        drop(client);
        close(tunnel).await;
        let info = info?;
        Ok(vec![DatabaseInfo {
            name: REDIS_SOURCE.to_owned(),
            size: info.used_memory.map(ByteSize::new),
            tables: u32::try_from(info.keyspace.len()).ok(),
        }])
    }

    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        check_source(db)?;
        let (mut client, tunnel) = connect(conn, HostKeyPolicy::RequireTrusted).await?;
        let info = redis::server_info(&mut client)
            .await
            .map_err(map_engine_error);
        drop(client);
        close(tunnel).await;
        let info = info?;
        Ok(DbCatalog {
            engine: DbEngine::Redis,
            tables: keyspace_tables(&info),
            server_version: info.version,
        })
    }

    async fn estimate(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        _selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError> {
        check_source(db)?;
        let (mut client, tunnel) = connect(conn, HostKeyPolicy::RequireTrusted).await?;
        let info = redis::server_info(&mut client)
            .await
            .map_err(map_engine_error);
        drop(client);
        close(tunnel).await;
        // The RDB is compact: the memory in use is an upper bound.
        Ok(ByteSize::new(info?.used_memory.unwrap_or(0)))
    }

    async fn dump(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        _selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError> {
        ctx.check()?;
        check_source(db)?;
        let a = redis_access(conn)?;
        let (mut client, tunnel) = connect(conn, HostKeyPolicy::RequireTrusted).await?;
        let result = async {
            let info = redis::server_info(&mut client)
                .await
                .map_err(map_engine_error)?;
            let mut writer = FuturesWrite(out);
            let bytes = if a.copy.is_ssh() {
                let saved = redis::bgsave_and_wait(
                    &mut client,
                    self.bgsave_timeout,
                    BGSAVE_POLL,
                    &ctx.cancel,
                )
                .await
                .map_err(map_engine_error)?;
                let path = redis::rdb_path(&mut client)
                    .await
                    .map_err(map_engine_error)?;
                tracing::info!(path = %path, lastsave = saved, "redis RDB saved: copying it by SFTP");
                let sftp = sftp_access(conn)?;
                let reader = FileSource::open(&*self.sftp, &sftp, &path).await?;
                let mut reader = FuturesRead(reader);
                redis::copy(&mut reader, &mut writer, &TransferSink(ctx), &ctx.cancel)
                    .await
                    .map_err(map_engine_error)?
            } else {
                let info = RedisConnInfo {
                    host: conn.host.to_string(),
                    port: a.port,
                    user: a.user.clone(),
                    password: a.password.clone(),
                    connect_timeout: conn.connect_timeout,
                };
                redis::fetch_rdb_with_cli(&info, &mut writer, &TransferSink(ctx), &ctx.cancel)
                    .await
                    .map_err(map_engine_error)?
            };
            Ok((info, bytes))
        }
        .await;
        drop(client);
        close(tunnel).await;
        let (info, bytes) = result?;
        let keys: u64 = info.keyspace.iter().map(|(_, k)| k).sum();
        Ok(DumpStats {
            engine: DbEngine::Redis,
            server_version: info.version.clone(),
            tables: u32::try_from(info.keyspace.len()).unwrap_or(u32::MAX),
            rows: keys,
            bytes,
            per_table: info
                .keyspace
                .iter()
                .map(|(db, keys)| TableDumpStats {
                    name: db.clone(),
                    rows: *keys,
                    bytes: 0,
                    detail: TableDumpDetail {
                        engine: Some("keyspace".to_owned()),
                        ..TableDumpDetail::default()
                    },
                })
                .collect(),
            objects: Vec::new(),
            warnings: Vec::new(),
        })
    }
}

#[async_trait]
impl AccessTester for RedisConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Redis
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let started = std::time::Instant::now();
        let (mut client, tunnel) = connect(conn, HostKeyPolicy::TrustOnFirstUse).await?;
        let info = redis::server_info(&mut client)
            .await
            .map_err(map_engine_error);
        let host_key = tunnel
            .as_ref()
            .and_then(|t| HostKeyFingerprint::new(t.host_key_fingerprint()).ok());
        drop(client);
        close(tunnel).await;
        let info = info?;
        let how = if redis_access(conn)?.copy.is_ssh() {
            "RDB por SSH".to_owned()
        } else {
            match arka_engines::cli_tools::find(&arka_engines::cli_tools::REDIS_CLI).await {
                Ok(tool) => tool.version_text,
                Err(e) => {
                    tracing::warn!(error = %e, "redis-cli is not usable");
                    "redis-cli not found".to_owned()
                }
            }
        };
        Ok(AccessTestReport {
            latency_ms: u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX),
            server_version: Some(format!("Redis {} · {how}", info.version)),
            host_key,
            authenticated: true,
            jump: false,
        })
    }
}

/// Where a restore uploads the RDB, next to the live one.
fn restore_path(live: &str) -> String {
    format!("{live}{RESTORE_SUFFIX}")
}

/// The instructions of a guided restore (Spanish: shown to the user).
#[must_use]
pub fn restore_instructions(live: &str) -> String {
    let uploaded = restore_path(live);
    format!(
        "RDB subido a {uploaded}. Para usarlo: detén Redis (p. ej. `sudo systemctl stop \
         redis`), sustituye {live} por {uploaded} (`mv {uploaded} {live}`) y vuelve a \
         arrancarlo. Arka no reinicia servicios."
    )
}

#[async_trait]
impl DatabaseRestorer for RedisConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Redis
    }

    /// Nothing is overwritten: the RDB is uploaded next to the live one.
    async fn database_exists(
        &self,
        _conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError> {
        check_source(db)?;
        Ok(false)
    }

    async fn restore_tracked(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        mode: &DbRestoreMode,
        _tables: &TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        _created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError> {
        check_source(db)?;
        if mode.replaces() {
            return Err(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                "Redis is restored by uploading the RDB next to the live one",
            ));
        }
        let sftp = sftp_access(conn).map_err(|_| {
            ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "restoring Redis needs the SSH (SFTP) login of the server: Arka uploads the RDB \
                 and you replace it",
            )
        })?;
        let (mut client, tunnel) = connect(conn, HostKeyPolicy::RequireTrusted).await?;
        let live = redis::rdb_path(&mut client).await.map_err(map_engine_error);
        drop(client);
        close(tunnel).await;
        let live = live?;
        let target = RemotePath::new(restore_path(&live))
            .map_err(|e| ConnectorError::new(ConnectorErrorKind::InvalidInput, e.to_string()))?;
        let meta = EntryMeta {
            unix_mode: Some(0o600),
            ..EntryMeta::default()
        };
        let bytes = FileWriter::write_atomic(&*self.sftp, &sftp, &target, &meta, sql, ctx).await?;
        let note = restore_instructions(&live);
        tracing::info!("{note}");
        Ok(DbRestoreStats {
            statements: 1,
            bytes,
            tables: Vec::new(),
            warnings: vec![note],
        })
    }

    async fn count_rows(
        &self,
        _conn: &ResolvedAccess,
        _db: &DbName,
        _tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        // The uploaded RDB is not loaded until the user replaces the live one.
        Ok(Vec::new())
    }

    async fn drop_database(
        &self,
        _conn: &ResolvedAccess,
        _db: &DbName,
    ) -> Result<(), ConnectorError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::{Host, Port, SecretRef, SshAuth, Username};
    use arka_domain::shared::ServerId;
    use secrecy::SecretString;

    use super::*;

    fn conn(copy: RedisCopy) -> ResolvedAccess {
        let reference = SecretRef::new("arka/x/redis").unwrap();
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            Access::Redis {
                port: Port::new(1).unwrap(),
                user: None,
                secret: Some(reference.clone()),
                copy,
            },
            Duration::from_secs(2),
            vec![(reference, SecretString::from("pw"))],
        )
    }

    #[test]
    fn the_sftp_login_comes_from_the_ssh_copy() {
        let ssh = RedisCopy::Ssh {
            port: Port::SSH,
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/x/sftp").unwrap()),
            host_key: None,
        };
        let c = sftp_access(&conn(ssh)).unwrap();
        assert!(matches!(c.access, Access::Sftp { ref user, .. } if user.as_str() == "deploy"));
        assert_eq!(
            sftp_access(&conn(RedisCopy::Network)).unwrap_err().kind,
            ConnectorErrorKind::Unsupported
        );
        assert!(
            restore_instructions("/var/lib/redis/dump.rdb")
                .contains("mv /var/lib/redis/dump.rdb.arka-restore /var/lib/redis/dump.rdb")
        );
        assert!(check_source(&DbName::new("other").unwrap()).is_err());
        assert_eq!(
            RedisConnector::new().dump_file_name(&DbName::new("redis").unwrap()),
            "dump.rdb"
        );
    }

    #[tokio::test]
    async fn an_unreachable_server_is_a_transient_error() {
        let err = RedisConnector::new()
            .test(&conn(RedisCopy::Network))
            .await
            .unwrap_err();
        assert!(err.is_transient(), "{err:?}");
        // An untrusted bastion is never used for a backup.
        let ssh = RedisCopy::Ssh {
            port: Port::new(1).unwrap(),
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/x/redis").unwrap()),
            host_key: None,
        };
        let err = RedisConnector::new()
            .list_databases(&conn(ssh))
            .await
            .unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
    }
}
