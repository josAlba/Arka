//! Health probes (SDD §10.1, schematic "sin conexión"): one per access kind, combined by a
//! [`CompositeHealthProbe`] according to the accesses of each server.
//!
//! The periodic probe is a cheap **reachability** check: it opens a TCP connection to the
//! endpoint the access would use (the server, the bastion of its tunnel, or this Mac) and, for
//! protocols that greet first (SSH/SFTP, Docker and tunnels over SSH, plain or explicit FTPS),
//! it reads the first bytes of their banner. It **never reads a secret nor authenticates**:
//! a wrong password, a changed host key or a TLS problem is what "Probar acceso"
//! ([`AccessTester`]) reports, not the 60-second monitor.
//!
//! Semantics:
//! - `Online`: the endpoint answered (and, when it greets, with the expected banner);
//! - `Degraded`: it answered but something is not trustworthy yet (an unconfirmed SSH host
//!   key, or a banner that is not the one of the protocol);
//! - `Offline`: nothing accepted the connection (network error or timeout);
//! - `Unknown`: the access cannot be probed on the network (it does not apply, or a tunnel
//!   with the SFTP credentials has no SFTP access).
//!
//! Databases and MongoDB are probed at TCP level only (their servers wait for the client, so
//! there is no banner to read); Redis over the network is the same. A local access is always
//! online.

use std::io::Read;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::ports::{HealthProbe, HealthReport};
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, FtpSecurity, RedisCopy, Server, ServerHealth,
};
use async_trait::async_trait;

/// Default connect timeout of a probe.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// How long a greeting is waited for (an SSH/FTP server sends it immediately).
const BANNER_TIMEOUT: Duration = Duration::from_secs(2);

const fn report(health: ServerHealth, latency_ms: Option<u32>) -> HealthReport {
    HealthReport { health, latency_ms }
}

/// The first bytes a protocol sends before the client says anything.
fn greeting_of(access: &Access) -> Option<&'static [u8]> {
    match access {
        Access::Sftp { .. } => Some(b"SSH-"),
        // Explicit FTPS starts with the FTP banner; implicit FTPS starts with TLS.
        Access::Ftp {
            security: FtpSecurity::Plain | FtpSecurity::ExplicitTls,
            ..
        } => Some(b"220"),
        Access::Docker {
            transport: DockerTransport::Ssh { .. },
            ..
        } => Some(b"SSH-"),
        Access::Redis {
            copy: RedisCopy::Ssh { .. },
            ..
        } => Some(b"SSH-"),
        _ => None,
    }
}

/// Whether the endpoint is reached through an SSH login whose host key was never confirmed.
/// Only a TCP/banner check is made in that case (nothing is trusted yet).
fn untrusted(access: &Access) -> bool {
    match access {
        Access::Sftp { host_key: None, .. } => true,
        Access::Sftp {
            jump: Some(jump), ..
        } => jump.host_key().is_none(),
        Access::Docker {
            transport: DockerTransport::Ssh { host_key: None, .. },
            ..
        } => true,
        Access::Redis {
            copy: RedisCopy::Ssh { host_key: None, .. },
            ..
        } => true,
        _ => access
            .tunnel()
            .and_then(|tunnel| tunnel.endpoint())
            .is_some_and(|endpoint| endpoint.host_key.is_none()),
    }
}

/// The endpoint the routine probe connects to, without resolving any secret:
/// the server itself, the bastion of its tunnel, or the SSH login its tunnel borrows.
fn endpoint_of(server: &Server, access: &Access) -> Option<(String, u16)> {
    if let Some(tunnel) = access.tunnel() {
        if let Some(endpoint) = tunnel.endpoint() {
            return Some((endpoint.host.to_string(), endpoint.port.get()));
        }
        // A tunnel with the SFTP credentials enters through the server's SFTP access.
        let sftp = server.effective_access(AccessKind::Sftp)?;
        return Some((server.host().to_string(), sftp.port()?.get()));
    }
    match access {
        // Through a bastion (ProxyJump) only the bastion is reachable from here.
        Access::Sftp {
            jump: Some(jump), ..
        } => jump
            .endpoint()
            .map(|endpoint| (endpoint.host.to_string(), endpoint.port.get())),
        Access::Local { .. } => None,
        Access::Docker {
            transport: DockerTransport::Local { .. },
            ..
        } => None,
        Access::Redis {
            copy: RedisCopy::Ssh { port, .. },
            ..
        } => Some((server.host().to_string(), port.get())),
        _ => Some((server.host().to_string(), access.port()?.get())),
    }
}

/// Probes one access kind of a server without authenticating.
pub struct AccessHealthProbe {
    kind: AccessKind,
    timeout: Duration,
}

impl AccessHealthProbe {
    #[must_use]
    pub const fn new(kind: AccessKind) -> Self {
        Self {
            kind,
            timeout: PROBE_TIMEOUT,
        }
    }

    /// MySQL / MariaDB health probe.
    #[must_use]
    pub const fn mysql() -> Self {
        Self::new(AccessKind::MySql)
    }

    /// PostgreSQL health probe (directly or through its tunnel).
    #[must_use]
    pub const fn postgres() -> Self {
        Self::new(AccessKind::Postgres)
    }

    /// FTP / FTPS health probe.
    #[must_use]
    pub const fn ftp() -> Self {
        Self::new(AccessKind::Ftp)
    }

    /// SFTP health probe.
    #[must_use]
    pub const fn sftp() -> Self {
        Self::new(AccessKind::Sftp)
    }

    /// MongoDB health probe (directly or through its tunnel).
    #[must_use]
    pub const fn mongo() -> Self {
        Self::new(AccessKind::Mongo)
    }

    /// Redis health probe (through SSH or over the network).
    #[must_use]
    pub const fn redis() -> Self {
        Self::new(AccessKind::Redis)
    }

    /// This Mac: always online.
    #[must_use]
    pub const fn local() -> Self {
        Self::new(AccessKind::Local)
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

    /// Connects (and reads the greeting, when the protocol has one) without credentials.
    async fn reach(&self, host: String, port: u16, banner: Option<&'static [u8]>) -> HealthReport {
        let timeout = self.timeout;
        let read_timeout = timeout.min(BANNER_TIMEOUT);
        let started = Instant::now();
        let outcome = tokio::task::spawn_blocking(move || {
            let addrs = (host.as_str(), port).to_socket_addrs().ok()?;
            for addr in addrs {
                let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
                    continue;
                };
                let Some(expected) = banner else {
                    return Some(true);
                };
                stream.set_read_timeout(Some(read_timeout)).ok();
                let mut buf = [0u8; 64];
                return Some(matches!(
                    stream.read(&mut buf),
                    Ok(n) if n >= expected.len() && buf[..expected.len()] == *expected
                ));
            }
            None
        })
        .await
        .unwrap_or(None);
        let latency = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        match outcome {
            Some(true) => report(ServerHealth::Online, Some(latency)),
            Some(false) => report(ServerHealth::Degraded, Some(latency)),
            None => report(ServerHealth::Offline, None),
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
        if matches!(
            &access,
            Access::Local { .. }
                | Access::Docker {
                    transport: DockerTransport::Local { .. },
                    ..
                }
        ) {
            return report(ServerHealth::Online, Some(0));
        }
        let Some((host, port)) = endpoint_of(server, &access) else {
            return report(ServerHealth::Unknown, None);
        };
        // A tunnel ends at an SSH login; a direct access greets with its own protocol (if any).
        let banner = if access.tunnel().is_some() {
            Some(&b"SSH-"[..])
        } else {
            greeting_of(&access)
        };
        let reached = self.reach(host, port, banner).await;
        if reached.health != ServerHealth::Offline && untrusted(&access) {
            return report(ServerHealth::Degraded, reached.latency_ms);
        }
        reached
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

    /// MySQL, PostgreSQL, SFTP, FTP, local, MongoDB and Redis probes.
    #[must_use]
    pub fn standard() -> Self {
        Self::new(vec![
            (AccessKind::MySql, Arc::new(AccessHealthProbe::mysql())),
            (
                AccessKind::Postgres,
                Arc::new(AccessHealthProbe::postgres()),
            ),
            (AccessKind::Sftp, Arc::new(AccessHealthProbe::sftp())),
            (AccessKind::Ftp, Arc::new(AccessHealthProbe::ftp())),
            (AccessKind::Local, Arc::new(AccessHealthProbe::local())),
            (AccessKind::Mongo, Arc::new(AccessHealthProbe::mongo())),
            (AccessKind::Redis, Arc::new(AccessHealthProbe::redis())),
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
    use arka_time::Timestamp;
    use std::net::TcpListener;

    use arka_application::testing::FINGERPRINT;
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
            Timestamp::now(),
        )
        .unwrap()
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

    #[test]
    fn routine_probes_never_use_credentials() {
        let trusted = sftp(22, Some(FINGERPRINT));
        assert!(!untrusted(&trusted));
        assert!(untrusted(&sftp(22, None)));
        let direct = Access::MySql {
            port: Port::new(3306).unwrap(),
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/web/mysql").unwrap(),
            tls: TlsMode::Disabled,
            tunnel: None,
            certificate: None,
        };
        assert!(!untrusted(&direct));
        assert_eq!(greeting_of(&direct), None);
        assert_eq!(greeting_of(&trusted), Some(&b"SSH-"[..]));
    }

    #[tokio::test]
    async fn local_is_online_and_refused_ports_are_offline() {
        let probe = CompositeHealthProbe::standard();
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
    async fn a_trusted_sftp_is_online_when_the_banner_is_ssh() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::Write as _;
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"SSH-2.0-OpenSSH_9.0\r\n");
            }
        });
        let report = AccessHealthProbe::sftp()
            .probe(&server(vec![sftp(port, Some(FINGERPRINT))]))
            .await;
        assert_eq!(report.health, ServerHealth::Online);
        assert!(report.latency_ms.is_some());
    }

    #[tokio::test]
    async fn a_reachable_but_wrong_banner_is_degraded() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::Write as _;
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"NOT-A-SSH-SERVER\r\n");
            }
        });
        let report = AccessHealthProbe::sftp()
            .probe(&server(vec![sftp(port, Some(FINGERPRINT))]))
            .await;
        assert_eq!(report.health, ServerHealth::Degraded);
    }

    #[tokio::test]
    async fn untrusted_sftp_is_only_checked_over_tcp() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let probe = AccessHealthProbe::sftp();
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
        let probe = CompositeHealthProbe::standard();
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
    async fn a_missing_secret_does_not_make_a_reachable_server_offline() {
        // The routine probe does not read the keychain: reachability is what it measures.
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            use std::io::Write as _;
            if let Ok((mut stream, _)) = listener.accept() {
                let _ = stream.write_all(b"SSH-2.0-OpenSSH_9.0\r\n");
            }
        });
        let report = AccessHealthProbe::sftp()
            .probe(&server(vec![sftp(port, Some(FINGERPRINT))]))
            .await;
        assert_eq!(report.health, ServerHealth::Online);
    }
}
