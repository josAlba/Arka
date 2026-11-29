//! SSH tunnels of the database accesses (SDD §6.2 `SshTunnel`, §16).
//!
//! Every operation opens its own tunnel (an ephemeral port of `127.0.0.1`) and closes it when
//! it ends, also when it fails or is cancelled (dropping the [`DbEndpoint`] closes it). The
//! bastion's host key follows the same TOFU rules as SFTP: only an access test connects to an
//! unknown key, to report it.

use std::time::Instant;

use arka_application::ports::{
    AccessTestReport, ConnectorError, ConnectorErrorKind, ResolvedAccess,
};
use arka_domain::inventory::{Access, HostKeyFingerprint, SshAuth, SshTunnel as TunnelConfig};
use arka_engines::sftp::SftpAuth;
use arka_engines::ssh_tunnel::{self, SshTunnel, SshTunnelInfo};

use super::errors::map_engine_error;
use super::mysql::with_timeout;
use super::sftp::{HostKeyPolicy, expand_home};

/// Where a database answers: directly, or the local end of a tunnel (kept open while the
/// endpoint lives).
#[derive(Debug)]
pub(crate) struct DbEndpoint {
    pub host: String,
    pub port: u16,
    pub tunnel: Option<SshTunnel>,
}

impl DbEndpoint {
    /// The host key the bastion presented (`SHA256:…`).
    pub fn host_key(&self) -> Option<&str> {
        self.tunnel.as_ref().map(SshTunnel::host_key_fingerprint)
    }

    /// Closes the tunnel and waits for it (dropping it also closes it).
    pub async fn close(self) {
        if let Some(t) = self.tunnel {
            t.close().await;
        }
    }
}

fn unresolved(tunnel: &TunnelConfig) -> ConnectorError {
    ConnectorError::new(
        ConnectorErrorKind::InvalidInput,
        format!(
            "the SSH tunnel {:?} must be resolved (Server::effective_access)",
            tunnel.via()
        ),
    )
}

/// The SSH host of a tunnel with its secrets. The tunnel must be resolved
/// (`Server::effective_access`: "same server" and the SFTP credentials made explicit).
pub(crate) fn tunnel_info(
    conn: &ResolvedAccess,
    tunnel: &TunnelConfig,
    policy: HostKeyPolicy,
) -> Result<SshTunnelInfo, ConnectorError> {
    let e = tunnel.endpoint().ok_or_else(|| unresolved(tunnel))?;
    if e.host_key.is_none() && policy == HostKeyPolicy::RequireTrusted {
        return Err(ConnectorError::new(
            ConnectorErrorKind::HostKeyUnknown,
            format!(
                "the SSH host key of the tunnel {} was never confirmed",
                e.host
            ),
        ));
    }
    let secret = |reference| {
        conn.secret(reference).cloned().ok_or_else(|| {
            ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                format!("secret {reference} was not resolved"),
            )
        })
    };
    let auth = match e.auth {
        SshAuth::Password(reference) => SftpAuth::Password(secret(reference)?),
        SshAuth::PrivateKey { path, passphrase } => SftpAuth::PrivateKey {
            path: expand_home(path.as_str()),
            passphrase: passphrase.as_ref().map(secret).transpose()?,
        },
    };
    Ok(SshTunnelInfo {
        host: e.host.to_string(),
        port: e.port.get(),
        user: e.user.as_str().to_owned(),
        auth,
        expected_host_key: e.host_key.map(|k| k.as_str().to_owned()),
    })
}

/// The endpoint of the database of `conn` (port `port`), through its tunnel if it has one.
/// Through a tunnel, the database host is the one the tunnel names as seen from its SSH host
/// (`127.0.0.1` through the server itself), or the server's host.
pub(crate) async fn db_endpoint(
    conn: &ResolvedAccess,
    port: u16,
    policy: HostKeyPolicy,
) -> Result<DbEndpoint, ConnectorError> {
    let Some(tunnel) = conn.access.tunnel() else {
        return Ok(DbEndpoint {
            host: conn.host.to_string(),
            port,
            tunnel: None,
        });
    };
    let info = tunnel_info(conn, tunnel, policy)?;
    let target = tunnel.effective_db_host(&conn.host).to_string();
    let open = with_timeout(conn.connect_timeout, "ssh tunnel", async {
        ssh_tunnel::open(&info, &target, port)
            .await
            .map_err(map_engine_error)
    })
    .await?;
    Ok(DbEndpoint {
        host: "127.0.0.1".to_owned(),
        port: open.local_port(),
        tunnel: Some(open),
    })
}

/// "Probar SSH": opens the tunnel of `conn` (accepting an unknown host key, to report it) and
/// closes it, without talking to the database.
pub(crate) async fn test_tunnel(conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
    let db_port = match &conn.access {
        Access::MySql {
            port,
            tunnel: Some(_),
            ..
        }
        | Access::Postgres {
            port,
            tunnel: Some(_),
            ..
        } => port.get(),
        _ => {
            return Err(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                "this access has no SSH tunnel",
            ));
        }
    };
    let started = Instant::now();
    let endpoint = db_endpoint(conn, db_port, HostKeyPolicy::TrustOnFirstUse).await?;
    let latency = started.elapsed();
    let host_key = endpoint
        .host_key()
        .and_then(|k| HostKeyFingerprint::new(k).ok());
    endpoint.close().await;
    Ok(AccessTestReport {
        latency_ms: u32::try_from(latency.as_millis()).unwrap_or(u32::MAX),
        server_version: None,
        host_key,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use arka_domain::inventory::{
        Access, Host, HostKeyFingerprint, KeyFilePath, Port, SecretRef, TlsMode, Username,
    };
    use arka_domain::shared::ServerId;
    use secrecy::{ExposeSecret, SecretString};

    use super::*;

    const FP: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";

    fn conn(
        auth: SshAuth,
        host_key: Option<&str>,
        secrets: Vec<(SecretRef, SecretString)>,
    ) -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("db.internal").unwrap(),
            Access::Postgres {
                port: Port::new(5432).unwrap(),
                user: Username::new("u").unwrap(),
                secret: SecretRef::new("arka/x/pg").unwrap(),
                tls: TlsMode::Disabled,
                tunnel: Some(TunnelConfig::new(
                    Host::parse("127.0.0.1").unwrap(),
                    Port::new(1).unwrap(),
                    Username::new("jump").unwrap(),
                    auth,
                    host_key.map(|k| HostKeyFingerprint::new(k).unwrap()),
                )),
            },
            Duration::from_secs(5),
            secrets,
        )
    }

    #[tokio::test]
    async fn backups_need_a_trusted_bastion() {
        let reference = SecretRef::new("arka/x/tunnel").unwrap();
        let c = conn(
            SshAuth::Password(reference.clone()),
            None,
            vec![(reference, SecretString::from("pw"))],
        );
        let err = db_endpoint(&c, 5432, HostKeyPolicy::RequireTrusted)
            .await
            .unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
        // The test connects anyway: nothing listens on port 1.
        let err = db_endpoint(&c, 5432, HostKeyPolicy::TrustOnFirstUse)
            .await
            .unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }

    #[test]
    fn keys_and_passphrases_are_resolved() {
        let reference = SecretRef::new("arka/x/phrase").unwrap();
        let c = conn(
            SshAuth::PrivateKey {
                path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                passphrase: Some(reference.clone()),
            },
            Some(FP),
            vec![(reference, SecretString::from("phrase"))],
        );
        let tunnel = c.access.tunnel().unwrap();
        let info = tunnel_info(&c, tunnel, HostKeyPolicy::RequireTrusted).unwrap();
        assert_eq!(info.expected_host_key.as_deref(), Some(FP));
        let SftpAuth::PrivateKey { path, passphrase } = info.auth else {
            panic!("a key");
        };
        assert!(!path.starts_with("~"));
        assert_eq!(passphrase.unwrap().expose_secret(), "phrase");
        // A missing secret is an input error.
        let c = conn(
            SshAuth::Password(SecretRef::new("arka/x/none").unwrap()),
            Some(FP),
            vec![],
        );
        let err = tunnel_info(
            &c,
            c.access.tunnel().unwrap(),
            HostKeyPolicy::RequireTrusted,
        )
        .unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::InvalidInput);
    }

    #[tokio::test]
    async fn without_a_tunnel_the_server_host_is_used() {
        let c = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("db.example.com").unwrap(),
            Access::local(),
            Duration::from_secs(5),
            vec![],
        );
        let e = db_endpoint(&c, 3306, HostKeyPolicy::RequireTrusted)
            .await
            .unwrap();
        assert_eq!(
            (e.host.as_str(), e.port, e.host_key()),
            ("db.example.com", 3306, None)
        );
    }
}
