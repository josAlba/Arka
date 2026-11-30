//! TLS certificate checks shared by FTPS and the databases (SDD §16): a certificate valid
//! for a public CA, or one pinned by its SHA-256 fingerprint on first use (TOFU, like an SSH
//! host key).
//!
//! The database drivers (`mysql_async`, `pg_dump`/`psql`, `mongodump`) cannot take a custom
//! certificate check, so [`open`] starts a **pinning proxy** on an ephemeral port of
//! `127.0.0.1`: every connection the driver opens there is carried to the server over a TLS
//! session that this module verified, and refused when the certificate is not the expected
//! one. Before listening, `open` runs one handshake on its own so a wrong or unknown
//! certificate is an error of `open` itself ([`EngineError::UntrustedCertificate`] or
//! [`EngineError::HostKeyMismatch`]), before any credential is sent.
//!
//! - MongoDB speaks TLS from the first byte: the driver talks plain TCP to the proxy.
//! - PostgreSQL asks for TLS with an `SSLRequest`: the proxy sends it to the server and
//!   also answers the driver's own `SSLRequest`, terminating its TLS with the throwaway
//!   certificate (`sslmode=require`, `channel_binding=disable` on the loopback hop). A server
//!   that sees TLS offers `SCRAM-SHA-256-PLUS`, which libpq refuses over a connection it
//!   believes is in clear; with TLS on both hops (and no channel binding, which would bind to
//!   the proxy's certificate) it picks plain `SCRAM-SHA-256`. A first message that is not an
//!   `SSLRequest` (an old libpq's cancel request) is carried as is.
//! - MySQL negotiates TLS inside its handshake (`CLIENT_SSL`): the proxy forwards the
//!   greeting and the driver's `SSLRequest`, then terminates the driver's TLS with a
//!   throwaway certificate (so the driver still sees a secure connection: `caching_sha2`
//!   sends the password only over one) and carries the bytes into the verified session.

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, Once, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::common::{CancellationToken, EngineError, Result};
use crate::sftp::fingerprints_match;

/// Time to connect and finish the TLS handshake with the server.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// MySQL: `CLIENT_SSL` in the capability flags.
const CLIENT_SSL: u32 = 0x0800;
/// PostgreSQL `SSLRequest`: length 8, code 80877103.
const POSTGRES_SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];
/// The biggest MySQL greeting or `SSLRequest` the proxy reads before TLS.
const MAX_PREAMBLE_PACKET: usize = 64 * 1024;

pub(crate) fn ensure_crypto_provider() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// `SHA256:<base64 without padding>` of a DER certificate (the format of SSH host keys).
#[must_use]
pub fn fingerprint_der(der: &[u8]) -> String {
    let digest = Sha256::digest(der);
    format!(
        "SHA256:{}",
        base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest)
    )
}

/// What the server presented over TLS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertInfo {
    /// SHA-256 of the leaf certificate (`SHA256:<base64>`).
    pub fingerprint: String,
    /// Valid for a public CA and the host name: no pin is needed.
    pub ca_valid: bool,
}

/// The certificate of the first handshake of a session (data connections and new proxied
/// connections present the same one).
pub(crate) type SeenCert = Arc<Mutex<Option<CertInfo>>>;

/// Accepts a certificate valid for a public CA, or the pinned one. Without a pin, any other
/// certificate is refused (and reported through `seen` for the user to confirm it).
#[derive(Debug)]
pub(crate) struct PinningVerifier {
    webpki: Arc<WebPkiServerVerifier>,
    expected: Option<String>,
    seen: SeenCert,
}

impl ServerCertVerifier for PinningVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> std::result::Result<ServerCertVerified, rustls::Error> {
        let fingerprint = fingerprint_der(end_entity.as_ref());
        let ca_valid = self
            .webpki
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
            .is_ok();
        let pinned = self
            .expected
            .as_deref()
            .is_some_and(|e| fingerprints_match(e, &fingerprint));
        if let Ok(mut seen) = self.seen.lock()
            && seen.is_none()
        {
            *seen = Some(CertInfo {
                fingerprint: fingerprint.clone(),
                ca_valid,
            });
        }
        if ca_valid || pinned {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(rustls::Error::General(format!(
                "certificate {fingerprint} is not trusted"
            )))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        self.webpki.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.webpki.supported_verify_schemes()
    }
}

/// A client configuration that trusts a public CA or the pinned certificate.
pub(crate) fn client_config(
    expected: Option<String>,
    seen: SeenCert,
) -> Result<Arc<rustls::ClientConfig>> {
    ensure_crypto_provider();
    let roots = RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let webpki = WebPkiServerVerifier::builder(Arc::new(roots))
        .build()
        .map_err(|e| EngineError::Internal(format!("tls roots: {e}")))?;
    let config = rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(PinningVerifier {
            webpki,
            expected,
            seen,
        }))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

/// The error of a refused certificate: unknown (to confirm) or different from the pin.
pub(crate) fn refused(expected: Option<&str>, presented: CertInfo) -> EngineError {
    match expected {
        Some(expected) if !fingerprints_match(expected, &presented.fingerprint) => {
            EngineError::HostKeyMismatch {
                expected: expected.to_owned(),
                actual: presented.fingerprint,
            }
        }
        _ => EngineError::UntrustedCertificate {
            fingerprint: presented.fingerprint,
        },
    }
}

/// How the protocol asks for TLS before the handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartTls {
    /// TLS from the first byte (MongoDB).
    Direct,
    /// An `SSLRequest` answered with `S` (PostgreSQL).
    Postgres,
    /// `CLIENT_SSL` in the server greeting and an `SSLRequest` packet (MySQL / MariaDB).
    MySql,
}

/// The server behind a [`TlsPinProxy`].
#[derive(Debug, Clone)]
pub struct PinTarget {
    pub host: String,
    pub port: u16,
    pub starttls: StartTls,
    /// The pinned certificate (`SHA256:…`). `None`: only a certificate valid for a public CA
    /// is accepted; any other is [`EngineError::UntrustedCertificate`] (TOFU).
    pub expected: Option<String>,
}

/// A running pinning proxy: `127.0.0.1:<local_port>` → verified TLS → the server.
pub struct TlsPinProxy {
    local: SocketAddr,
    cert: CertInfo,
    stop: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for TlsPinProxy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsPinProxy")
            .field("local", &self.local)
            .field("cert", &self.cert)
            .finish_non_exhaustive()
    }
}

impl TlsPinProxy {
    #[must_use]
    pub const fn local_port(&self) -> u16 {
        self.local.port()
    }

    /// The certificate the server presented (verified: valid for a public CA or pinned).
    #[must_use]
    pub const fn certificate(&self) -> &CertInfo {
        &self.cert
    }

    /// Stops listening and cuts the proxied connections (waits for it).
    pub async fn close(mut self) {
        self.stop.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for TlsPinProxy {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

fn server_name(host: &str) -> ServerName<'static> {
    ServerName::try_from(host.to_owned())
        .unwrap_or(ServerName::IpAddress(IpAddr::from([0, 0, 0, 0]).into()))
}

/// Checks the certificate of `target` once and starts the proxy. An unknown certificate
/// ([`EngineError::UntrustedCertificate`]), a different one ([`EngineError::HostKeyMismatch`])
/// or a server that does not offer TLS ([`EngineError::Tls`]) is an error, before anything
/// else is sent.
pub async fn open(target: &PinTarget) -> Result<TlsPinProxy> {
    let seen: SeenCert = Arc::new(Mutex::new(None));
    let config = client_config(target.expected.clone(), Arc::clone(&seen))?;
    let probe = tokio::time::timeout(HANDSHAKE_TIMEOUT, async {
        let mut tcp = connect(target).await?;
        match target.starttls {
            StartTls::Direct => {}
            StartTls::Postgres => postgres_ssl_request(&mut tcp).await?,
            StartTls::MySql => {
                let greeting = read_mysql_packet(&mut tcp).await?;
                check_mysql_greeting(&greeting)?;
                tcp.write_all(&own_mysql_ssl_request()).await.map_err(io)?;
            }
        }
        handshake(&config, target, tcp, &seen).await
    })
    .await
    .map_err(|_| {
        EngineError::Timeout(format!(
            "tls: {}:{} did not finish the handshake after {}s",
            target.host,
            target.port,
            HANDSHAKE_TIMEOUT.as_secs()
        ))
    })??;
    let mut probe = probe;
    let _ = probe.shutdown().await;
    let cert = seen
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .ok_or_else(|| EngineError::Protocol("tls: no certificate received".to_owned()))?;
    let listener = TcpListener::bind(("127.0.0.1", 0))
        .await
        .map_err(|e| EngineError::from_io(&e, "tls proxy: local listener"))?;
    let local = listener
        .local_addr()
        .map_err(|e| EngineError::from_io(&e, "tls proxy: local listener"))?;
    let stop = CancellationToken::new();
    let task = tokio::spawn(serve(listener, target.clone(), config, stop.clone()));
    tracing::debug!(%local, host = %target.host, port = target.port, starttls = ?target.starttls, "tls pinning proxy ready");
    Ok(TlsPinProxy {
        local,
        cert,
        stop,
        task: Some(task),
    })
}

fn io(e: std::io::Error) -> EngineError {
    EngineError::from_io(&e, "tls proxy")
}

async fn connect(target: &PinTarget) -> Result<TcpStream> {
    let tcp = TcpStream::connect((target.host.as_str(), target.port))
        .await
        .map_err(|e| EngineError::from_io(&e, &format!("{}:{}", target.host, target.port)))?;
    let _ = tcp.set_nodelay(true);
    Ok(tcp)
}

async fn handshake(
    config: &Arc<rustls::ClientConfig>,
    target: &PinTarget,
    tcp: TcpStream,
    seen: &SeenCert,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let connector = tokio_rustls::TlsConnector::from(Arc::clone(config));
    match connector.connect(server_name(&target.host), tcp).await {
        Ok(stream) => Ok(stream),
        Err(e) => {
            let presented = seen.lock().ok().and_then(|s| s.clone());
            Err(match presented {
                Some(cert) if !cert.ca_valid => refused(target.expected.as_deref(), cert),
                _ => EngineError::Tls(format!("{}:{}: {e}", target.host, target.port)),
            })
        }
    }
}

/// PostgreSQL: `SSLRequest` and its one-byte answer.
async fn postgres_ssl_request(tcp: &mut TcpStream) -> Result<()> {
    tcp.write_all(&POSTGRES_SSL_REQUEST).await.map_err(io)?;
    let mut answer = [0u8; 1];
    tcp.read_exact(&mut answer).await.map_err(io)?;
    match answer[0] {
        b'S' => Ok(()),
        b'N' => Err(EngineError::Tls("the server does not offer TLS".to_owned())),
        other => Err(EngineError::Protocol(format!(
            "postgres: unexpected answer {other:#x} to SSLRequest"
        ))),
    }
}

/// One MySQL packet before TLS (header included).
async fn read_mysql_packet<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Vec<u8>> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header).await.map_err(io)?;
    let len = usize::from(header[0]) | usize::from(header[1]) << 8 | usize::from(header[2]) << 16;
    if len > MAX_PREAMBLE_PACKET {
        return Err(EngineError::Protocol(format!(
            "mysql: packet of {len} bytes before TLS"
        )));
    }
    let mut packet = vec![0u8; 4 + len];
    packet[..4].copy_from_slice(&header);
    stream.read_exact(&mut packet[4..]).await.map_err(io)?;
    Ok(packet)
}

/// The greeting must offer TLS (an error packet is reported as such).
fn check_mysql_greeting(packet: &[u8]) -> Result<()> {
    let payload = packet.get(4..).unwrap_or_default();
    if payload.first() == Some(&0xff) {
        let message = String::from_utf8_lossy(payload.get(3..).unwrap_or_default()).into_owned();
        return Err(EngineError::Network(format!("mysql: {message}")));
    }
    if mysql_greeting_caps(payload)? & CLIENT_SSL == 0 {
        return Err(EngineError::Tls("the server does not offer TLS".to_owned()));
    }
    Ok(())
}

/// The lower capability flags of a protocol-10 greeting.
fn mysql_greeting_caps(payload: &[u8]) -> Result<u32> {
    let bad = || EngineError::Protocol("mysql: malformed server greeting".to_owned());
    if payload.first() != Some(&10) {
        return Err(bad());
    }
    let version_end = payload
        .iter()
        .skip(1)
        .position(|b| *b == 0)
        .ok_or_else(bad)?
        + 1;
    // NUL, connection id (4), auth data part 1 (8), filler (1).
    let at = version_end + 1 + 4 + 8 + 1;
    let lo = payload.get(at..at + 2).ok_or_else(bad)?;
    Ok(u32::from(lo[0]) | u32::from(lo[1]) << 8)
}

/// An `SSLRequest` of the proxy itself (only for the certificate check of `open`).
fn own_mysql_ssl_request() -> Vec<u8> {
    // CLIENT_LONG_PASSWORD | CLIENT_PROTOCOL_41 | CLIENT_SSL | CLIENT_SECURE_CONNECTION |
    // CLIENT_PLUGIN_AUTH.
    let caps: u32 = 0x0001 | 0x0200 | CLIENT_SSL | 0x8000 | 0x0008_0000;
    let mut packet = vec![32, 0, 0, 1];
    packet.extend_from_slice(&caps.to_le_bytes());
    packet.extend_from_slice(&(16u32 << 20).to_le_bytes());
    packet.push(45); // utf8mb4_general_ci
    packet.extend_from_slice(&[0; 23]);
    packet
}

/// Accept loop: one verified TLS session to the server per local connection.
async fn serve(
    listener: TcpListener,
    target: PinTarget,
    config: Arc<rustls::ClientConfig>,
    stop: CancellationToken,
) {
    loop {
        let accepted = tokio::select! {
            biased;
            () = stop.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let (client, _) = match accepted {
            Ok(pair) => pair,
            Err(e) => {
                tracing::debug!(error = %e, "tls proxy: accept failed");
                continue;
            }
        };
        let _ = client.set_nodelay(true);
        let target = target.clone();
        let config = Arc::clone(&config);
        let stop = stop.clone();
        tokio::spawn(async move {
            tokio::select! {
                biased;
                () = stop.cancelled() => {}
                res = relay(client, &target, &config) => {
                    if let Err(e) = res {
                        tracing::warn!(host = %target.host, port = target.port, error = %e, "tls proxy: connection refused");
                    }
                }
            }
        });
    }
    tracing::debug!("tls pinning proxy closed");
}

async fn relay(
    mut client: TcpStream,
    target: &PinTarget,
    config: &Arc<rustls::ClientConfig>,
) -> Result<()> {
    let seen: SeenCert = Arc::new(Mutex::new(None));
    let mut upstream = tokio::time::timeout(HANDSHAKE_TIMEOUT, connect(target))
        .await
        .map_err(|_| EngineError::Timeout("tls proxy: connect".to_owned()))??;
    match target.starttls {
        StartTls::Direct => {
            let mut server = handshake(config, target, upstream, &seen).await?;
            pump(&mut client, &mut server).await
        }
        StartTls::Postgres => {
            let mut first = [0u8; 8];
            client.read_exact(&mut first).await.map_err(io)?;
            postgres_ssl_request(&mut upstream).await?;
            let mut server = handshake(config, target, upstream, &seen).await?;
            if first == POSTGRES_SSL_REQUEST {
                client.write_all(b"S").await.map_err(io)?;
                let acceptor = tokio_rustls::TlsAcceptor::from(loopback_server_config()?);
                let mut local = acceptor.accept(client).await.map_err(io)?;
                pump(&mut local, &mut server).await
            } else {
                server.write_all(&first).await.map_err(io)?;
                pump(&mut client, &mut server).await
            }
        }
        StartTls::MySql => {
            let greeting = read_mysql_packet(&mut upstream).await?;
            if let Err(e) = check_mysql_greeting(&greeting) {
                // An error packet (host blocked, too many connections) reaches the driver.
                if greeting.get(4) == Some(&0xff) {
                    let _ = client.write_all(&greeting).await;
                }
                return Err(e);
            }
            client.write_all(&greeting).await.map_err(io)?;
            let request = read_mysql_packet(&mut client).await?;
            let caps = request
                .get(4..8)
                .map_or(0, |c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]));
            if caps & CLIENT_SSL == 0 {
                return Err(EngineError::Protocol(
                    "mysql: the driver did not ask for TLS on the loopback hop".to_owned(),
                ));
            }
            upstream.write_all(&request).await.map_err(io)?;
            let mut server = handshake(config, target, upstream, &seen).await?;
            let acceptor = tokio_rustls::TlsAcceptor::from(loopback_server_config()?);
            let mut local = acceptor.accept(client).await.map_err(io)?;
            pump(&mut local, &mut server).await
        }
    }
}

async fn pump<A, B>(a: &mut A, b: &mut B) -> Result<()>
where
    A: AsyncRead + AsyncWrite + Unpin,
    B: AsyncRead + AsyncWrite + Unpin,
{
    if let Err(e) = tokio::io::copy_bidirectional(a, b).await {
        tracing::debug!(error = %e, "tls proxy: connection ended");
    }
    Ok(())
}

/// The throwaway certificate of the loopback hop of MySQL and PostgreSQL (generated once per
/// process).
fn loopback_server_config() -> Result<Arc<rustls::ServerConfig>> {
    static CONFIG: OnceLock<std::result::Result<Arc<rustls::ServerConfig>, String>> =
        OnceLock::new();
    CONFIG
        .get_or_init(|| {
            ensure_crypto_provider();
            let key = rcgen::KeyPair::generate().map_err(|e| e.to_string())?;
            let cert = rcgen::CertificateParams::new(vec!["localhost".to_owned()])
                .and_then(|params| params.self_signed(&key))
                .map_err(|e| e.to_string())?;
            let key = PrivateKeyDer::try_from(key.serialize_der()).map_err(str::to_owned)?;
            rustls::ServerConfig::builder()
                .with_no_client_auth()
                .with_single_cert(vec![cert.der().clone()], key)
                .map(Arc::new)
                .map_err(|e| e.to_string())
        })
        .clone()
        .map_err(|e| EngineError::Internal(format!("tls proxy: loopback certificate: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_look_like_ssh_ones() {
        let fp = fingerprint_der(b"certificate");
        assert!(fp.starts_with("SHA256:"));
        assert_eq!(fp.len(), "SHA256:".len() + 43);
        assert!(!fp.ends_with('='));
    }

    #[test]
    fn a_refused_certificate_is_unknown_or_a_mismatch() {
        let cert = CertInfo {
            fingerprint: "SHA256:abc".into(),
            ca_valid: false,
        };
        assert!(matches!(
            refused(None, cert.clone()),
            EngineError::UntrustedCertificate { .. }
        ));
        assert!(matches!(
            refused(Some("SHA256:other"), cert),
            EngineError::HostKeyMismatch { .. }
        ));
    }

    fn greeting(caps: u16) -> Vec<u8> {
        let mut payload = vec![10];
        payload.extend_from_slice(b"8.4.3\0");
        payload.extend_from_slice(&[1, 0, 0, 0]);
        payload.extend_from_slice(&[0; 8]);
        payload.push(0);
        payload.extend_from_slice(&caps.to_le_bytes());
        let len = payload.len();
        let mut packet = vec![u8::try_from(len).unwrap(), 0, 0, 0];
        packet.extend(payload);
        packet
    }

    #[test]
    fn a_mysql_greeting_without_tls_is_refused() {
        assert!(check_mysql_greeting(&greeting(0x0800 | 0x0200)).is_ok());
        assert!(matches!(
            check_mysql_greeting(&greeting(0x0200)),
            Err(EngineError::Tls(_))
        ));
        assert!(matches!(
            check_mysql_greeting(&[1, 0, 0, 0, 9]),
            Err(EngineError::Protocol(_))
        ));
    }

    #[test]
    fn the_own_ssl_request_asks_for_tls() {
        let packet = own_mysql_ssl_request();
        assert_eq!(packet.len(), 4 + 32);
        let caps = u32::from_le_bytes([packet[4], packet[5], packet[6], packet[7]]);
        assert_ne!(caps & CLIENT_SSL, 0);
    }

    #[test]
    fn the_loopback_certificate_is_generated_once() {
        let a = loopback_server_config().unwrap();
        let b = loopback_server_config().unwrap();
        assert!(Arc::ptr_eq(&a, &b));
    }

    /// A TLS echo server with a self-signed certificate (`postgres`: answers the `SSLRequest`
    /// first, with `S`, or `N` when `tls` is false). Returns its port and the fingerprint.
    async fn echo_server(postgres: bool, tls: bool) -> (u16, String) {
        ensure_crypto_provider();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = rcgen::CertificateParams::new(vec!["db.test".to_owned()])
            .unwrap()
            .self_signed(&key)
            .unwrap();
        let fingerprint = fingerprint_der(cert.der());
        let config = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                PrivateKeyDer::try_from(key.serialize_der()).unwrap(),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut tcp, _)) = listener.accept().await else {
                    return;
                };
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if postgres {
                        let mut request = [0u8; 8];
                        if tcp.read_exact(&mut request).await.is_err() {
                            return;
                        }
                        let _ = tcp.write_all(if tls { b"S" } else { b"N" }).await;
                        if !tls {
                            return;
                        }
                    }
                    let Ok(mut stream) = acceptor.accept(tcp).await else {
                        return;
                    };
                    let mut buf = [0u8; 64];
                    while let Ok(n) = stream.read(&mut buf).await {
                        if n == 0 || stream.write_all(&buf[..n]).await.is_err() {
                            return;
                        }
                        let _ = stream.flush().await;
                    }
                });
            }
        });
        (port, fingerprint)
    }

    fn target(port: u16, starttls: StartTls, expected: Option<String>) -> PinTarget {
        PinTarget {
            host: "127.0.0.1".into(),
            port,
            starttls,
            expected,
        }
    }

    /// Sends 8 bytes in clear through the proxy and reads them back (for PostgreSQL, a first
    /// message that is not an `SSLRequest` is carried as is).
    async fn ping(proxy: &TlsPinProxy) -> Vec<u8> {
        let mut local = TcpStream::connect(("127.0.0.1", proxy.local_port()))
            .await
            .unwrap();
        local.write_all(b"pingpong").await.unwrap();
        let mut back = [0u8; 8];
        local.read_exact(&mut back).await.unwrap();
        back.to_vec()
    }

    /// A TLS client that accepts any certificate (like libpq with `sslmode=require`).
    #[derive(Debug)]
    struct AnyCert(Arc<rustls::crypto::CryptoProvider>);

    impl ServerCertVerifier for AnyCert {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> std::result::Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls12_signature(
                m,
                c,
                d,
                &self.0.signature_verification_algorithms,
            )
        }
        fn verify_tls13_signature(
            &self,
            m: &[u8],
            c: &CertificateDer<'_>,
            d: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            rustls::crypto::verify_tls13_signature(
                m,
                c,
                d,
                &self.0.signature_verification_algorithms,
            )
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.signature_verification_algorithms.supported_schemes()
        }
    }

    #[tokio::test]
    async fn postgres_drivers_get_tls_on_the_loopback_hop() {
        let (port, fingerprint) = echo_server(true, true).await;
        let proxy = open(&target(port, StartTls::Postgres, Some(fingerprint)))
            .await
            .unwrap();
        let mut local = TcpStream::connect(("127.0.0.1", proxy.local_port()))
            .await
            .unwrap();
        local.write_all(&POSTGRES_SSL_REQUEST).await.unwrap();
        let mut answer = [0u8; 1];
        local.read_exact(&mut answer).await.unwrap();
        assert_eq!(&answer, b"S");
        let config = rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCert(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))))
            .with_no_client_auth();
        let mut tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(server_name("127.0.0.1"), local)
            .await
            .unwrap();
        tls.write_all(b"ping").await.unwrap();
        tls.flush().await.unwrap();
        let mut back = [0u8; 4];
        tls.read_exact(&mut back).await.unwrap();
        assert_eq!(&back, b"ping");
        proxy.close().await;
    }

    #[tokio::test]
    async fn an_unknown_certificate_is_reported_and_a_pinned_one_is_carried() {
        for postgres in [false, true] {
            let starttls = if postgres {
                StartTls::Postgres
            } else {
                StartTls::Direct
            };
            let (port, fingerprint) = echo_server(postgres, true).await;
            match open(&target(port, starttls, None)).await.unwrap_err() {
                EngineError::UntrustedCertificate { fingerprint: seen } => {
                    assert_eq!(seen, fingerprint);
                }
                other => panic!("expected UntrustedCertificate, got {other:?}"),
            }
            let proxy = open(&target(port, starttls, Some(fingerprint.clone())))
                .await
                .unwrap();
            assert_eq!(proxy.certificate().fingerprint, fingerprint);
            assert!(!proxy.certificate().ca_valid);
            assert_eq!(ping(&proxy).await, b"pingpong");
            assert_eq!(
                ping(&proxy).await,
                b"pingpong",
                "every connection is carried"
            );
            proxy.close().await;
            let other = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s".to_owned();
            assert!(matches!(
                open(&target(port, starttls, Some(other)))
                    .await
                    .unwrap_err(),
                EngineError::HostKeyMismatch { .. }
            ));
        }
    }

    #[tokio::test]
    async fn a_server_without_tls_is_never_reached_in_clear() {
        let (port, fingerprint) = echo_server(true, false).await;
        assert!(matches!(
            open(&target(port, StartTls::Postgres, Some(fingerprint)))
                .await
                .unwrap_err(),
            EngineError::Tls(_)
        ));
    }

    #[tokio::test]
    async fn an_unreachable_server_is_transient() {
        let err = open(&PinTarget {
            host: "127.0.0.1".into(),
            port: 1,
            starttls: StartTls::Postgres,
            expected: None,
        })
        .await
        .unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }
}
