//! SSH tunnel (local port forwarding) to reach a database that only listens inside a private
//! network (SDD §6.2 `SshTunnel`, §16).
//!
//! - [`open`] connects to the bastion with the same TOFU check as SFTP: the SHA-256 fingerprint
//!   of the host key is computed **before** authenticating; an expected fingerprint that does
//!   not match aborts with [`EngineError::HostKeyMismatch`]. Without an expected fingerprint
//!   the connection also stops after the key exchange, without authenticating, and the
//!   fingerprint is returned to be confirmed ([`EngineError::HostKeyUnconfirmed`]).
//! - It listens on an ephemeral port of `127.0.0.1` and forwards every accepted connection to
//!   `target_host:target_port` through a `direct-tcpip` channel. Every operation opens its own
//!   tunnel, so two concurrent copies never share (or cross) ports.
//! - [`SshTunnel::close`] (or dropping the tunnel) stops listening, cuts the forwarded
//!   connections and disconnects from the bastion.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use russh::client::{self, Handle};
use russh::keys::{HashAlg, PublicKeyOrCertificate};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::common::{CancellationToken, EngineError, Result};
use crate::sftp::{SftpAuth, fingerprints_match};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Tunnels currently open in this process (observability and tests).
static OPEN_TUNNELS: AtomicUsize = AtomicUsize::new(0);

/// Number of tunnels open right now.
#[must_use]
pub fn open_tunnels() -> usize {
    OPEN_TUNNELS.load(Ordering::SeqCst)
}

/// The bastion of a tunnel. `Debug` does not show secrets.
#[derive(Debug, Clone)]
pub struct SshTunnelInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub auth: SftpAuth,
    /// Expected fingerprint (`SHA256:…`). `None` = first use (TOFU).
    pub expected_host_key: Option<String>,
    /// The bastion to jump through first (`ProxyJump`, SDD §6.2): the TCP connection goes
    /// through a tunnel opened on it, and the SSH handshake (and this host's TOFU check) is
    /// still end to end with `host`. A bastion of a bastion is not supported.
    pub jump: Option<Box<SshTunnelInfo>>,
}

fn fingerprint_of(key: &PublicKeyOrCertificate) -> String {
    match key {
        PublicKeyOrCertificate::PublicKey { key, .. } => {
            key.fingerprint(HashAlg::Sha256).to_string()
        }
        PublicKeyOrCertificate::Certificate(cert) => {
            cert.public_key().fingerprint(HashAlg::Sha256).to_string()
        }
    }
}

pub(crate) struct Checker {
    expected: Option<String>,
    seen: Arc<Mutex<Option<String>>>,
    /// The tunnel through the bastion, if any: the handler lives as long as the session, so
    /// the tunnel is closed when the session ends.
    _via: Option<SshTunnel>,
}

impl client::Handler for Checker {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> std::result::Result<bool, Self::Error> {
        let fp = fingerprint_of(server_public_key);
        let accepted = self
            .expected
            .as_deref()
            .is_none_or(|expected| fingerprints_match(expected, &fp));
        if let Ok(mut seen) = self.seen.lock() {
            *seen = Some(fp);
        }
        Ok(accepted)
    }
}

pub(crate) fn map_ssh_err(err: russh::Error) -> EngineError {
    use russh::Error as E;
    match err {
        E::IO(e) => EngineError::from_io(&e, "ssh tunnel"),
        E::ConnectionTimeout | E::KeepaliveTimeout | E::InactivityTimeout | E::Elapsed(_) => {
            EngineError::Timeout(format!("ssh tunnel: {err}"))
        }
        E::Disconnect | E::HUP | E::SendError | E::RecvError => {
            EngineError::Network(format!("ssh tunnel: {err}"))
        }
        E::NotAuthenticated | E::NoAuthMethod | E::UnsupportedAuthMethod => {
            EngineError::Auth(format!("ssh tunnel: {err}"))
        }
        E::CouldNotReadKey | E::Keys(_) | E::SshKey(_) => {
            EngineError::Auth(format!("ssh tunnel: cannot use private key: {err}"))
        }
        E::ChannelOpenFailure(reason) => EngineError::PermissionDenied(format!(
            "ssh tunnel: the bastion refused to forward the connection ({reason:?}); \
             is AllowTcpForwarding enabled?"
        )),
        other => EngineError::Protocol(format!("ssh tunnel: {other}")),
    }
}

/// Connects and authenticates to the bastion. Returns the session and its fingerprint.
/// Also the SSH login of the Docker engine (`docker`). Without an expected fingerprint it
/// never authenticates: [`EngineError::HostKeyUnconfirmed`].
pub(crate) async fn connect_ssh(info: &SshTunnelInfo) -> Result<(Handle<Checker>, String)> {
    tracing::debug!(host = %info.host, port = info.port, user = %info.user, "opening ssh tunnel");
    // Through a bastion, the TCP connection goes to the local end of a tunnel on it.
    let via = match info.jump.as_deref() {
        None => None,
        Some(jump) if jump.jump.is_some() => {
            return Err(EngineError::InvalidInput(
                "a bastion reached through another bastion is not supported".to_owned(),
            ));
        }
        Some(jump) => Some(Box::pin(open(jump, &info.host, info.port)).await?),
    };
    let socket = match &via {
        None => TcpStream::connect((info.host.as_str(), info.port)).await,
        Some(tunnel) => TcpStream::connect(("127.0.0.1", tunnel.local_port())).await,
    }
    .map_err(|e| EngineError::from_io(&e, &format!("{}:{}", info.host, info.port)))?;
    let _ = socket.set_nodelay(true);
    let seen = Arc::new(Mutex::new(None));
    let handler = Checker {
        expected: info.expected_host_key.clone(),
        seen: Arc::clone(&seen),
        _via: via,
    };
    let config = Arc::new(client::Config {
        keepalive_interval: Some(Duration::from_secs(30)),
        keepalive_max: 3,
        ..client::Config::default()
    });
    let connected = client::connect_stream(config, socket, handler).await;
    let fingerprint = seen.lock().ok().and_then(|s| s.clone());
    let mut handle = match connected {
        Ok(h) => h,
        Err(russh::Error::UnknownKey) => {
            let actual = fingerprint.unwrap_or_default();
            let expected = info.expected_host_key.clone().unwrap_or_default();
            tracing::warn!(host = %info.host, %expected, %actual, "ssh tunnel host key mismatch");
            return Err(EngineError::HostKeyMismatch { expected, actual });
        }
        Err(e) => return Err(map_ssh_err(e)),
    };
    let fingerprint = fingerprint
        .ok_or_else(|| EngineError::Protocol("server host key not received".to_owned()))?;
    if info.expected_host_key.is_none() {
        // First use: stop before authenticating (no password reaches an unknown key).
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
        tracing::debug!(host = %info.host, %fingerprint, "ssh host key not confirmed yet");
        return Err(EngineError::HostKeyUnconfirmed { fingerprint });
    }
    let authenticated = crate::ssh_auth::authenticate(&mut handle, &info.user, &info.auth).await?;
    if !authenticated {
        return Err(EngineError::Auth(format!(
            "ssh tunnel: authentication rejected for user {}",
            info.user
        )));
    }
    Ok((handle, fingerprint))
}

/// The fingerprint of the SSH host key of `host:port`, without authenticating (like
/// `ssh-keyscan`): the first step of TOFU, and how tests reach a fresh server.
pub async fn scan_host_key(host: &str, port: u16) -> Result<String> {
    let info = SshTunnelInfo {
        host: host.to_owned(),
        port,
        user: String::new(),
        auth: SftpAuth::Password(secrecy::SecretString::from(String::new())),
        expected_host_key: None,
        jump: None,
    };
    match tokio::time::timeout(CONNECT_TIMEOUT, connect_ssh(&info)).await {
        Ok(Err(EngineError::HostKeyUnconfirmed { fingerprint })) => Ok(fingerprint),
        Ok(Err(e)) => Err(e),
        Ok(Ok(_)) => Err(EngineError::Internal(
            "an unconfirmed host key authenticated".to_owned(),
        )),
        Err(_) => Err(EngineError::Timeout(format!(
            "ssh connection to {host}:{port} not established after {}s",
            CONNECT_TIMEOUT.as_secs()
        ))),
    }
}

/// An open tunnel: `127.0.0.1:<local_port>` → bastion → `target`.
pub struct SshTunnel {
    local: SocketAddr,
    fingerprint: String,
    latency: Duration,
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for SshTunnel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshTunnel")
            .field("local", &self.local)
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// Opens a tunnel to `target_host:target_port` (as seen from the bastion).
pub async fn open(info: &SshTunnelInfo, target_host: &str, target_port: u16) -> Result<SshTunnel> {
    let started = Instant::now();
    let (handle, fingerprint) = match tokio::time::timeout(CONNECT_TIMEOUT, connect_ssh(info)).await
    {
        Ok(res) => res?,
        Err(_) => {
            return Err(EngineError::Timeout(format!(
                "ssh tunnel to {}:{} not established after {}s",
                info.host,
                info.port,
                CONNECT_TIMEOUT.as_secs()
            )));
        }
    };
    let latency = started.elapsed();
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| EngineError::from_io(&e, "ssh tunnel: local listener"))?;
    let local = listener
        .local_addr()
        .map_err(|e| EngineError::from_io(&e, "ssh tunnel: local listener"))?;
    let stop = CancellationToken::new();
    let handle = Arc::new(handle);
    let task = tokio::spawn(forward(
        listener,
        Arc::clone(&handle),
        target_host.to_owned(),
        target_port,
        stop.clone(),
    ));
    OPEN_TUNNELS.fetch_add(1, Ordering::SeqCst);
    tracing::debug!(%local, target = %target_host, target_port, "ssh tunnel ready");
    Ok(SshTunnel {
        local,
        fingerprint,
        latency,
        stop,
        task: Some(task),
    })
}

/// Accept loop: one `direct-tcpip` channel per local connection.
async fn forward(
    listener: TcpListener,
    handle: Arc<Handle<Checker>>,
    target_host: String,
    target_port: u16,
    stop: CancellationToken,
) {
    loop {
        let accepted = tokio::select! {
            biased;
            () = stop.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let (mut socket, peer) = match accepted {
            Ok(pair) => pair,
            Err(e) => {
                tracing::debug!(error = %e, "ssh tunnel: accept failed");
                continue;
            }
        };
        let handle = Arc::clone(&handle);
        let host = target_host.clone();
        let stop = stop.clone();
        tokio::spawn(async move {
            let channel = match handle
                .channel_open_direct_tcpip(
                    host.clone(),
                    u32::from(target_port),
                    "127.0.0.1",
                    u32::from(peer.port()),
                )
                .await
            {
                Ok(c) => c,
                Err(e) => {
                    tracing::warn!(target = %host, target_port, error = %map_ssh_err(e), "ssh tunnel: forwarding refused");
                    return;
                }
            };
            let mut remote = channel.into_stream();
            tokio::select! {
                biased;
                () = stop.cancelled() => {}
                res = tokio::io::copy_bidirectional(&mut socket, &mut remote) => {
                    if let Err(e) = res {
                        tracing::debug!(error = %e, "ssh tunnel: forwarded connection ended");
                    }
                }
            }
        });
    }
    drop(listener);
    let _ = handle
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
    tracing::debug!("ssh tunnel closed");
}

impl SshTunnel {
    /// Local end of the tunnel (`127.0.0.1`).
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local
    }

    #[must_use]
    pub const fn local_port(&self) -> u16 {
        self.local.port()
    }

    /// Host key fingerprint of the bastion (`SHA256:…`), to trust it (TOFU).
    #[must_use]
    pub fn host_key_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// Time to connect and authenticate to the bastion.
    #[must_use]
    pub const fn latency(&self) -> Duration {
        self.latency
    }

    /// Stops listening, cuts the forwarded connections and disconnects (waits for it).
    pub async fn close(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for SshTunnel {
    fn drop(&mut self) {
        // The accept task sees the token, stops listening and disconnects on its own.
        self.stop.cancel();
        OPEN_TUNNELS.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(test)]
mod tests {
    use secrecy::SecretString;

    use super::*;

    #[test]
    fn debug_hides_secrets() {
        let info = SshTunnelInfo {
            host: "bastion".into(),
            port: 22,
            user: "u".into(),
            auth: SftpAuth::Password(SecretString::from("hunter2")),
            expected_host_key: None,
            jump: None,
        };
        assert!(!format!("{info:?}").contains("hunter2"));
    }

    #[tokio::test]
    async fn an_unreachable_bastion_is_transient() {
        let info = SshTunnelInfo {
            host: "127.0.0.1".into(),
            port: 1,
            user: "u".into(),
            auth: SftpAuth::Password(SecretString::from("p")),
            expected_host_key: None,
            jump: None,
        };
        let err = open(&info, "db", 5432).await.unwrap_err();
        assert!(err.is_transient(), "{err:?}");
        assert_eq!(open_tunnels(), 0);
    }
}
