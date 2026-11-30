//! FTP / FTPS connector over `arka_engines::ftp` (`suppaftp`, rustls).
//!
//! - Plain FTP is allowed (the schematic shows an open lock); FTPS explicit and implicit.
//! - A certificate that is not valid for a public CA must be confirmed once (TOFU, like an SSH
//!   host key): backups refuse an unknown one (`HostKeyUnknown`) and a changed one
//!   (`HostKeyMismatch`); only [`AccessTester`] reports it for the user to trust it.
//! - An FTP connection runs one transfer at a time: idle logged-in connections are pooled per
//!   server/access and reused (a reader gives its connection back once read to the end; idle
//!   connections are dropped after [`FtpConnector::IDLE_TIMEOUT`]).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, EntryMeta, FileFilter,
    FileListing, FileSource, FileWriter, ListingObserver, RemoteEntry, RemoteStat, ResolvedAccess,
    Transfer, TransferContext,
};
use arka_domain::inventory::{Access, AccessKind, FtpSecurity, HostKeyFingerprint};
use arka_domain::shared::ServerId;
use arka_domain::tasks::RemotePath;
use arka_engines::ftp::{self, FtpClient, FtpConnInfo, FtpTls};
use arka_engines::local_write::WriteMeta;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use super::compat::{FuturesRead, TokioRead};
use super::errors::map_engine_error;
use super::files::{
    IgnoreCollector, ScanBridge, cancellable, engine_filter, hooks, into_listing, one_level,
    to_port_entry,
};
use super::mysql::with_timeout;
use super::sftp::HostKeyPolicy;

/// Connection data of a resolved FTP access.
pub(crate) fn conn_info(
    conn: &ResolvedAccess,
    policy: HostKeyPolicy,
) -> Result<FtpConnInfo, ConnectorError> {
    let Access::Ftp {
        port,
        user,
        secret,
        security,
        certificate,
    } = &conn.access
    else {
        return Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("not an FTP access: {}", conn.kind()),
        ));
    };
    let password = conn.secret(secret).cloned().ok_or_else(|| {
        ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("secret {secret} was not resolved"),
        )
    })?;
    Ok(FtpConnInfo {
        host: conn.host.to_string(),
        port: port.get(),
        user: user.as_str().to_owned(),
        password,
        tls: match security {
            FtpSecurity::Plain => FtpTls::None,
            FtpSecurity::ExplicitTls => FtpTls::Explicit,
            FtpSecurity::ImplicitTls => FtpTls::Implicit,
        },
        expected_cert: certificate.as_ref().map(|c| c.as_str().to_owned()),
        accept_unknown_cert: policy == HostKeyPolicy::TrustOnFirstUse,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PoolKey {
    server: ServerId,
    host: String,
    port: u16,
    user: String,
    tls: String,
    cert: Option<String>,
}

impl PoolKey {
    fn of(conn: &ResolvedAccess, info: &FtpConnInfo) -> Self {
        Self {
            server: conn.server_id,
            host: info.host.clone(),
            port: info.port,
            user: info.user.clone(),
            tls: format!("{:?}", info.tls),
            cert: info.expected_cert.clone(),
        }
    }
}

type Pool = Arc<Mutex<HashMap<PoolKey, Vec<(FtpClient, Instant)>>>>;

/// `FileSource` + `FileWriter` + `AccessTester` for [`AccessKind::Ftp`].
pub struct FtpConnector {
    pool: Pool,
    idle_timeout: Duration,
}

impl Default for FtpConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for FtpConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let idle: usize = lock(&self.pool).values().map(Vec::len).sum();
        f.debug_struct("FtpConnector")
            .field("idle_connections", &idle)
            .finish_non_exhaustive()
    }
}

fn lock(pool: &Pool) -> std::sync::MutexGuard<'_, HashMap<PoolKey, Vec<(FtpClient, Instant)>>> {
    pool.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether a connection that failed with `err` can serve another request.
fn reusable(err: &ConnectorError) -> bool {
    !matches!(
        err.kind,
        ConnectorErrorKind::Network
            | ConnectorErrorKind::Timeout
            | ConnectorErrorKind::Protocol
            | ConnectorErrorKind::Cancelled
            | ConnectorErrorKind::Internal
    )
}

impl FtpConnector {
    /// Idle connections older than this are closed.
    pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
    /// Idle connections kept per access.
    const MAX_IDLE: usize = 4;

    #[must_use]
    pub fn new() -> Self {
        Self {
            pool: Arc::new(Mutex::new(HashMap::new())),
            idle_timeout: Self::IDLE_TIMEOUT,
        }
    }

    /// An idle connection of the pool (still alive) or a new one.
    async fn take(&self, conn: &ResolvedAccess) -> Result<(PoolKey, FtpClient), ConnectorError> {
        let info = conn_info(conn, HostKeyPolicy::RequireTrusted)?;
        let key = PoolKey::of(conn, &info);
        loop {
            let idle = {
                let mut pool = lock(&self.pool);
                let now = Instant::now();
                for list in pool.values_mut() {
                    list.retain(|(_, at)| now.duration_since(*at) < self.idle_timeout);
                }
                pool.get_mut(&key).and_then(Vec::pop)
            };
            match idle {
                Some((mut client, _)) => {
                    if client.is_alive().await {
                        return Ok((key, client));
                    }
                }
                None => break,
            }
        }
        let client = with_timeout(conn.connect_timeout, "ftp", async {
            ftp::connect(&info).await.map_err(map_engine_error)
        })
        .await?;
        Ok((key, client))
    }

    fn give_back(pool: &Pool, key: PoolKey, client: FtpClient) {
        let mut pool = lock(pool);
        let list = pool.entry(key).or_default();
        if list.len() < Self::MAX_IDLE {
            list.push((client, Instant::now()));
        }
    }

    /// Returns the connection to the pool unless `res` says it is broken.
    fn settle<T>(&self, key: PoolKey, client: FtpClient, res: &Result<T, ConnectorError>) {
        match res {
            Err(e) if !reusable(e) => drop(client),
            _ => Self::give_back(&self.pool, key, client),
        }
    }

    /// Closes every pooled connection (application shutdown).
    pub async fn close_all(&self) {
        let clients: Vec<FtpClient> = lock(&self.pool)
            .drain()
            .flat_map(|(_, list)| list.into_iter().map(|(c, _)| c))
            .collect();
        for client in clients {
            client.quit().await;
        }
    }
}

/// One pooled connection for a whole operation of the file explorer (`RemoteFs`).
impl FtpConnector {
    /// Runs `op` on a pooled connection, which it hands back with the result; the
    /// connection returns to the pool unless the result says it is broken.
    pub(crate) async fn run<'a, T: Send + 'a>(
        &self,
        conn: &ResolvedAccess,
        op: impl FnOnce(
            FtpClient,
        )
            -> futures::future::BoxFuture<'a, (FtpClient, Result<T, ConnectorError>)>,
    ) -> Result<T, ConnectorError> {
        let (key, client) = self.take(conn).await?;
        let (client, res) = op(client).await;
        self.settle(key, client, &res);
        res
    }

    /// Free bytes where `path` lives (`AVBL`, SDD §10.9); `Unsupported` when the server
    /// does not announce it in `FEAT`.
    pub(crate) async fn avbl(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<u64, ConnectorError> {
        let path = path.to_owned();
        self.run(conn, move |mut client| {
            Box::pin(async move {
                let res = match client.avbl(&path).await {
                    Ok(Some(free)) => Ok(free),
                    Ok(None) => Err(ConnectorError::new(
                        ConnectorErrorKind::Unsupported,
                        "the FTP server does not report its free space (AVBL)",
                    )),
                    Err(e) => Err(map_engine_error(e)),
                };
                (client, res)
            })
        })
        .await
    }

    /// Opens `path` from `offset` on its own pooled connection (given back once read).
    pub(crate) async fn open_at(
        &self,
        conn: &ResolvedAccess,
        path: &str,
        offset: u64,
    ) -> Result<ftp::FtpReader, ConnectorError> {
        let (key, client) = self.take(conn).await?;
        let pool = Arc::clone(&self.pool);
        let release: Box<dyn FnOnce(FtpClient) + Send> =
            Box::new(move |c| Self::give_back(&pool, key, c));
        client
            .open_at(path, offset, Some(release))
            .await
            .map_err(map_engine_error)
    }
}

impl FtpConnector {
    async fn list_with(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Option<Arc<dyn ListingObserver>>,
    ) -> Result<FileListing, ConnectorError> {
        let (include, exclude, options) = engine_filter(filter);
        let ignore = IgnoreCollector::for_filter(filter);
        let progress = ScanBridge::sink(observer, None);
        let listing = cancellable(cancel, async {
            let (key, mut client) = self.take(conn).await?;
            let res = client
                .list_walking(
                    root.as_str(),
                    &include,
                    &exclude,
                    options,
                    hooks(IgnoreCollector::hook(ignore.as_ref()), progress),
                )
                .await
                .map_err(map_engine_error);
            self.settle(key, client, &res);
            res
        })
        .await?;
        Ok(into_listing(listing, root.as_str(), ignore.as_ref()))
    }
}

#[async_trait]
impl FileSource for FtpConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Ftp
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError> {
        self.list_with(conn, root, filter, cancel, None).await
    }

    async fn list_observed(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Arc<dyn ListingObserver>,
    ) -> Result<FileListing, ConnectorError> {
        self.list_with(conn, root, filter, cancel, Some(observer))
            .await
    }

    async fn read_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        let (key, mut client) = self.take(conn).await?;
        let res = client
            .list_detailed(path.as_str(), &[], &one_level(), Default::default())
            .await
            .map_err(map_engine_error);
        self.settle(key, client, &res);
        Ok(res?.entries.into_iter().map(to_port_entry).collect())
    }

    async fn open(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        let (key, client) = self.take(conn).await?;
        let pool = Arc::clone(&self.pool);
        let release: Box<dyn FnOnce(FtpClient) + Send> =
            Box::new(move |c| Self::give_back(&pool, key, c));
        let reader = client
            .open(path, Some(release))
            .await
            .map_err(map_engine_error)?;
        Ok(Box::new(TokioRead(reader)))
    }
}

#[async_trait]
impl AccessTester for FtpConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Ftp
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let info = conn_info(conn, HostKeyPolicy::TrustOnFirstUse)?;
        let probe = with_timeout(conn.connect_timeout, "ftp", async {
            ftp::probe(&info).await.map_err(map_engine_error)
        })
        .await?;
        let banner = probe
            .banner
            .trim_start_matches(|c: char| c.is_ascii_digit() || c == '-' || c == ' ')
            .trim()
            .to_owned();
        Ok(AccessTestReport {
            latency_ms: u32::try_from(probe.latency.as_millis()).unwrap_or(u32::MAX),
            server_version: Some(banner).filter(|b| !b.is_empty()),
            // Only a certificate without a valid CA needs the user's confirmation.
            host_key: probe
                .cert
                .filter(|c| !c.ca_valid)
                .and_then(|c| HostKeyFingerprint::new(&c.fingerprint).ok()),
        })
    }
}

/// The tester of the health probes: it never sends credentials to a server whose certificate
/// was not confirmed (an unknown one is `HostKeyUnknown`, so the server shows as degraded).
#[derive(Debug, Clone, Copy, Default)]
pub struct FtpHealthTester;

#[async_trait]
impl AccessTester for FtpHealthTester {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Ftp
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let info = conn_info(conn, HostKeyPolicy::RequireTrusted)?;
        let probe = with_timeout(conn.connect_timeout, "ftp", async {
            ftp::probe(&info).await.map_err(map_engine_error)
        })
        .await?;
        Ok(AccessTestReport {
            latency_ms: u32::try_from(probe.latency.as_millis()).unwrap_or(u32::MAX),
            server_version: None,
            host_key: None,
        })
    }
}

fn write_meta(meta: &EntryMeta) -> WriteMeta {
    WriteMeta {
        mtime: meta.modified.map(|m| m.timestamp()),
        mode: meta.unix_mode,
    }
}

#[async_trait]
impl FileWriter for FtpConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Ftp
    }

    async fn check_writable(
        &self,
        conn: &ResolvedAccess,
        dir: &RemotePath,
    ) -> Result<(), ConnectorError> {
        let (key, mut client) = self.take(conn).await?;
        let res = client
            .check_writable(dir.as_str())
            .await
            .map_err(map_engine_error);
        self.settle(key, client, &res);
        res
    }

    async fn exists(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Option<RemoteStat>, ConnectorError> {
        let (key, mut client) = self.take(conn).await?;
        let res = client.stat(path.as_str()).await.map_err(map_engine_error);
        self.settle(key, client, &res);
        Ok(res?.map(|s| RemoteStat {
            is_dir: s.is_dir,
            size: s.size,
            modified: s.mtime.and_then(|t| DateTime::<Utc>::from_timestamp(t, 0)),
        }))
    }

    async fn create_dir_all(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<(), ConnectorError> {
        let (key, mut client) = self.take(conn).await?;
        let res = client
            .create_dir_all(path.as_str())
            .await
            .map_err(map_engine_error);
        self.settle(key, client, &res);
        res
    }

    async fn write_atomic(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        meta: &EntryMeta,
        data: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
    ) -> Result<u64, ConnectorError> {
        let (key, mut client) = self.take(conn).await?;
        let progress = |written| {
            ctx.report(Transfer {
                bytes: written,
                items: 0,
                current_item: None,
            });
        };
        let res = client
            .write_atomic(
                path.as_str(),
                write_meta(meta),
                FuturesRead(data),
                &progress,
                &ctx.cancel,
            )
            .await
            .map_err(map_engine_error);
        self.settle(key, client, &res);
        res
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::{Host, Port, SecretRef, Username};
    use secrecy::{ExposeSecret, SecretString};

    use super::*;

    const FP: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";

    fn resolved(security: FtpSecurity, cert: Option<&str>, port: u16) -> ResolvedAccess {
        let reference = SecretRef::new("arka/web/ftp").unwrap();
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            Access::Ftp {
                port: Port::new(port).unwrap(),
                user: Username::new("deploy").unwrap(),
                secret: reference.clone(),
                security,
                certificate: cert.map(|c| HostKeyFingerprint::new(c).unwrap()),
            },
            Duration::from_secs(5),
            vec![(reference, SecretString::from("pw"))],
        )
    }

    #[test]
    fn builds_connection_info() {
        let info = conn_info(
            &resolved(FtpSecurity::ImplicitTls, Some(FP), 990),
            HostKeyPolicy::RequireTrusted,
        )
        .unwrap();
        assert_eq!(info.tls, FtpTls::Implicit);
        assert_eq!(info.expected_cert.as_deref(), Some(FP));
        assert!(!info.accept_unknown_cert);
        assert_eq!(info.password.expose_secret(), "pw");
        let tofu = conn_info(
            &resolved(FtpSecurity::Plain, None, 21),
            HostKeyPolicy::TrustOnFirstUse,
        )
        .unwrap();
        assert_eq!(tofu.tls, FtpTls::None);
        assert!(tofu.accept_unknown_cert);
        let local = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("localhost").unwrap(),
            Access::local(),
            Duration::from_secs(1),
            vec![],
        );
        assert_eq!(
            conn_info(&local, HostKeyPolicy::RequireTrusted)
                .unwrap_err()
                .kind,
            ConnectorErrorKind::InvalidInput
        );
    }

    #[tokio::test]
    async fn unreachable_servers_are_transient() {
        let c = resolved(FtpSecurity::ExplicitTls, None, 1);
        assert!(
            FtpConnector::new()
                .test(&c)
                .await
                .unwrap_err()
                .is_transient()
        );
        let err = FtpConnector::new().open(&c, "/a").await.err().unwrap();
        assert!(err.is_transient(), "{err:?}");
    }
}
