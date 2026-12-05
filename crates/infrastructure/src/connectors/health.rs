//! Health probes (SDD §10, schematic "sin conexión"): one per access kind, combined by a
//! [`CompositeHealthProbe`] according to the accesses of each server.
//!
//! A probe connects and authenticates with the [`AccessTester`] of its kind:
//! - success → `Online` (with the latency);
//! - network error or timeout → `Offline`;
//! - reachable but failing (credentials, permissions, TLS, changed host key…) → `Degraded`;
//! - SFTP access, or database behind an SSH tunnel, whose host key was never confirmed: only a
//!   TCP connection (to the server or to the bastion) is attempted (no credentials are sent to
//!   an unverified host) → `Degraded` if it answers, else `Offline`.
//! - FTPS whose certificate is neither valid for a public CA nor confirmed → `Degraded`
//!   (its tester refuses it before logging in).
//! - A database connects as its backups do: a pinned TLS certificate is checked, one never
//!   pinned keeps the connection of the backups (the transit lock shows it as unverified).

use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::ports::{
    AccessTester, ConnectorErrorKind, HealthProbe, HealthReport, SecretError, SecretStore,
};
use arka_application::resolve_access;
use arka_domain::inventory::{Access, AccessKind, Server, ServerHealth};
use async_trait::async_trait;

use super::{FtpHealthTester, LocalConnector, MySqlConnector, PostgresConnector, SftpConnector};

/// Default connect timeout of a probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

fn health_of_error(kind: ConnectorErrorKind) -> ServerHealth {
    match kind {
        ConnectorErrorKind::Network | ConnectorErrorKind::Timeout => ServerHealth::Offline,
        ConnectorErrorKind::Cancelled => ServerHealth::Unknown,
        _ => ServerHealth::Degraded,
    }
}

const fn report(health: ServerHealth, latency_ms: Option<u32>) -> HealthReport {
    HealthReport { health, latency_ms }
}

/// Probes one access kind of a server through its [`AccessTester`].
pub struct AccessHealthProbe {
    kind: AccessKind,
    tester: Arc<dyn AccessTester>,
    secrets: Arc<dyn SecretStore>,
    timeout: Duration,
}

impl AccessHealthProbe {
    #[must_use]
    pub fn new(
        kind: AccessKind,
        tester: Arc<dyn AccessTester>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            kind,
            tester,
            secrets,
            timeout: PROBE_TIMEOUT,
        }
    }

    /// MySQL / MariaDB health probe.
    #[must_use]
    pub fn mysql(secrets: Arc<dyn SecretStore>) -> Self {
        Self::new(
            AccessKind::MySql,
            Arc::new(MySqlConnector::for_health()),
            secrets,
        )
    }

    /// PostgreSQL health probe (directly or through its tunnel).
    #[must_use]
    pub fn postgres(secrets: Arc<dyn SecretStore>) -> Self {
        Self::new(
            AccessKind::Postgres,
            Arc::new(PostgresConnector::for_health()),
            secrets,
        )
    }

    /// FTP / FTPS health probe (an unconfirmed certificate is never sent credentials).
    #[must_use]
    pub fn ftp(secrets: Arc<dyn SecretStore>) -> Self {
        Self::new(AccessKind::Ftp, Arc::new(FtpHealthTester), secrets)
    }

    /// SFTP health probe (its own connector: probes never reuse backup sessions).
    #[must_use]
    pub fn sftp(secrets: Arc<dyn SecretStore>) -> Self {
        Self::new(AccessKind::Sftp, Arc::new(SftpConnector::new()), secrets)
    }

    /// MongoDB health probe (directly or through its tunnel).
    #[must_use]
    pub fn mongo(secrets: Arc<dyn SecretStore>) -> Self {
        Self::new(
            AccessKind::Mongo,
            Arc::new(super::MongoConnector::for_health()),
            secrets,
        )
    }

    /// Redis health probe (through SSH or over the network).
    #[must_use]
    pub fn redis(secrets: Arc<dyn SecretStore>) -> Self {
        Self::new(
            AccessKind::Redis,
            Arc::new(super::RedisConnector::new()),
            secrets,
        )
    }

    /// This Mac: always online.
    #[must_use]
    pub fn local(secrets: Arc<dyn SecretStore>) -> Self {
        Self::new(AccessKind::Local, Arc::new(LocalConnector::new()), secrets)
    }

    #[must_use]
    pub const fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    #[must_use]
    pub const fn kind(&self) -> AccessKind {
        self.kind
    }

    async fn tcp_only(&self, host: String, port: u16) -> HealthReport {
        let target = (host, port);
        let timeout = self.timeout;
        let started = Instant::now();
        let reachable = tokio::task::spawn_blocking(move || {
            target.to_socket_addrs().ok().is_some_and(|mut addrs| {
                addrs.any(|addr| TcpStream::connect_timeout(&addr, timeout).is_ok())
            })
        })
        .await
        .unwrap_or(false);
        if reachable {
            let ms = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
            report(ServerHealth::Degraded, Some(ms))
        } else {
            report(ServerHealth::Offline, None)
        }
    }
}

#[async_trait]
impl HealthProbe for AccessHealthProbe {
    async fn probe(&self, server: &Server) -> HealthReport {
        // Resolved: a tunnel through the server itself or with the SFTP login made explicit.
        let Some(access) = server.effective_access(self.kind) else {
            return report(ServerHealth::Unknown, None);
        };
        let access = &access;
        if let Access::Redis {
            copy:
                arka_domain::inventory::RedisCopy::Ssh {
                    host_key: None,
                    port,
                    ..
                },
            ..
        } = access
        {
            return self.tcp_only(server.host().to_string(), port.get()).await;
        }
        if let Access::Sftp {
            host_key: None,
            port,
            ..
        } = access
        {
            return self.tcp_only(server.host().to_string(), port.get()).await;
        }
        if let Some(e) = access.tunnel().and_then(|t| t.endpoint())
            && e.host_key.is_none()
        {
            return self.tcp_only(e.host.to_string(), e.port.get()).await;
        }
        let conn = match resolve_access(
            &*self.secrets,
            server.id(),
            server.host(),
            access,
            self.timeout,
        )
        .await
        {
            Ok(conn) => conn,
            Err(SecretError::NotFound(_)) => return report(ServerHealth::Degraded, None),
            Err(SecretError::Unavailable(_)) => return report(ServerHealth::Unknown, None),
        };
        match self.tester.test(&conn).await {
            Ok(test) => report(ServerHealth::Online, Some(test.latency_ms)),
            Err(e) => {
                tracing::debug!(server_id = %server.id(), access = %self.kind, error = %e, "health probe failed");
                report(health_of_error(e.kind), None)
            }
        }
    }
}

/// Picks the probes that apply to the accesses of each server and combines their results:
/// all online → `Online` (best latency); all offline → `Offline`; otherwise `Degraded`.
/// A server without probe-able accesses is `Unknown`.
pub struct CompositeHealthProbe {
    probes: Vec<(AccessKind, Arc<dyn HealthProbe>)>,
}

impl CompositeHealthProbe {
    #[must_use]
    pub fn new(probes: Vec<(AccessKind, Arc<dyn HealthProbe>)>) -> Self {
        Self { probes }
    }

    /// MySQL, PostgreSQL, SFTP, FTP and local probes.
    #[must_use]
    pub fn standard(secrets: &Arc<dyn SecretStore>) -> Self {
        Self::new(vec![
            (
                AccessKind::MySql,
                Arc::new(AccessHealthProbe::mysql(secrets.clone())),
            ),
            (
                AccessKind::Postgres,
                Arc::new(AccessHealthProbe::postgres(secrets.clone())),
            ),
            (
                AccessKind::Sftp,
                Arc::new(AccessHealthProbe::sftp(secrets.clone())),
            ),
            (
                AccessKind::Ftp,
                Arc::new(AccessHealthProbe::ftp(secrets.clone())),
            ),
            (
                AccessKind::Local,
                Arc::new(AccessHealthProbe::local(secrets.clone())),
            ),
            (
                AccessKind::Mongo,
                Arc::new(AccessHealthProbe::mongo(secrets.clone())),
            ),
            (
                AccessKind::Redis,
                Arc::new(AccessHealthProbe::redis(secrets.clone())),
            ),
        ])
    }

    /// Combines the reports of the accesses of one server.
    #[must_use]
    pub fn combine(reports: &[HealthReport]) -> HealthReport {
        let known: Vec<_> = reports
            .iter()
            .filter(|r| r.health != ServerHealth::Unknown)
            .collect();
        if known.is_empty() {
            return report(ServerHealth::Unknown, None);
        }
        let latency = known.iter().filter_map(|r| r.latency_ms).min();
        let all = |h: ServerHealth| known.iter().all(|r| r.health == h);
        if all(ServerHealth::Online) {
            report(ServerHealth::Online, latency)
        } else if all(ServerHealth::Offline) {
            report(ServerHealth::Offline, None)
        } else {
            report(ServerHealth::Degraded, latency)
        }
    }
}

#[async_trait]
impl HealthProbe for CompositeHealthProbe {
    async fn probe(&self, server: &Server) -> HealthReport {
        let kinds = server.access_kinds();
        let probes = self
            .probes
            .iter()
            .filter(|(kind, _)| kinds.contains(kind))
            .map(|(_, probe)| probe.probe(server));
        let reports = futures::future::join_all(probes).await;
        Self::combine(&reports)
    }
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use arka_application::testing::{FINGERPRINT, MemorySecretStore};
    use arka_domain::inventory::{
        Host, HostKeyFingerprint, Port, SecretRef, ServerName, SshAuth, TlsMode, Username,
    };
    use arka_domain::shared::ServerId;

    use super::*;

    fn server(accesses: Vec<Access>) -> Server {
        Server::register(
            ServerId::new(),
            ServerName::new("web-01").unwrap(),
            Host::parse("127.0.0.1").unwrap(),
            accesses,
            vec![],
            chrono::Utc::now(),
        )
        .unwrap()
    }

    fn secrets() -> Arc<dyn SecretStore> {
        let store = MemorySecretStore::default();
        store.insert("arka/web/mysql", "pw");
        store.insert("arka/web/sftp", "pw");
        Arc::new(store)
    }

    fn sftp(port: u16, host_key: Option<&str>) -> Access {
        Access::Sftp {
            port: Port::new(port).unwrap(),
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/web/sftp").unwrap()),
            host_key: host_key.map(|k| HostKeyFingerprint::new(k).unwrap()),
            jump: None,
        }
    }

    #[test]
    fn combines_reports() {
        let on = report(ServerHealth::Online, Some(5));
        let on2 = report(ServerHealth::Online, Some(3));
        let off = report(ServerHealth::Offline, None);
        let unknown = report(ServerHealth::Unknown, None);
        assert_eq!(
            CompositeHealthProbe::combine(&[on, on2]),
            report(ServerHealth::Online, Some(3))
        );
        assert_eq!(
            CompositeHealthProbe::combine(&[off, off]).health,
            ServerHealth::Offline
        );
        assert_eq!(
            CompositeHealthProbe::combine(&[on, off]).health,
            ServerHealth::Degraded
        );
        assert_eq!(
            CompositeHealthProbe::combine(&[unknown, on]).health,
            ServerHealth::Online
        );
        assert_eq!(
            CompositeHealthProbe::combine(&[]).health,
            ServerHealth::Unknown
        );
    }

    #[tokio::test]
    async fn local_is_online_and_refused_ports_are_offline() {
        let secrets = secrets();
        let probe = CompositeHealthProbe::standard(&secrets);
        assert_eq!(
            probe.probe(&server(vec![Access::local()])).await.health,
            ServerHealth::Online
        );
        let mysql = Access::MySql {
            port: Port::new(1).unwrap(),
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/web/mysql").unwrap(),
            tls: TlsMode::Disabled,
            tunnel: None,
            certificate: None,
        };
        assert_eq!(
            probe.probe(&server(vec![mysql])).await.health,
            ServerHealth::Offline
        );
        assert_eq!(
            probe
                .probe(&server(vec![sftp(1, Some(FINGERPRINT))]))
                .await
                .health,
            ServerHealth::Offline
        );
    }

    #[tokio::test]
    async fn untrusted_sftp_is_only_checked_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let probe = AccessHealthProbe::sftp(secrets());
        let report = probe.probe(&server(vec![sftp(port, None)])).await;
        assert_eq!(report.health, ServerHealth::Degraded);
        drop(listener);
    }

    #[tokio::test]
    async fn an_untrusted_tunnel_is_only_checked_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let tunnel = arka_domain::inventory::SshTunnel::new(
            Host::parse("127.0.0.1").unwrap(),
            Port::new(port).unwrap(),
            Username::new("jump").unwrap(),
            SshAuth::Password(SecretRef::new("arka/web/sftp").unwrap()),
            None,
        );
        let pg = Access::Postgres {
            port: Port::new(1).unwrap(),
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/web/mysql").unwrap(),
            tls: TlsMode::Disabled,
            tunnel: Some(tunnel),
            certificate: None,
        };
        let probe = CompositeHealthProbe::standard(&secrets());
        assert_eq!(
            probe.probe(&server(vec![pg])).await.health,
            ServerHealth::Degraded
        );
        drop(listener);
        let ftp = Access::Ftp {
            port: Port::new(1).unwrap(),
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/web/sftp").unwrap(),
            security: arka_domain::inventory::FtpSecurity::Plain,
            certificate: None,
        };
        assert_eq!(
            probe.probe(&server(vec![ftp])).await.health,
            ServerHealth::Offline
        );
    }

    #[tokio::test]
    async fn missing_secret_is_degraded() {
        let probe = AccessHealthProbe::sftp(Arc::new(MemorySecretStore::default()));
        let report = probe.probe(&server(vec![sftp(1, Some(FINGERPRINT))])).await;
        assert_eq!(report.health, ServerHealth::Degraded);
    }
}
