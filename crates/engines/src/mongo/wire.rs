//! A minimal MongoDB client (wire protocol `OP_MSG`, MongoDB 3.6+): enough for the access
//! test, the wizard (databases, collections and their counts), the replica-set detection of
//! the dump and the validation of a restore. Dumps and restores use the official tools.
//!
//! Authentication: SCRAM-SHA-256 (MongoDB 4.0+) or SCRAM-SHA-1, as the server offers them for
//! the user (`saslSupportedMechs`). The password never leaves this process except as the
//! SCRAM proof.

use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use secrecy::{ExposeSecret, SecretString};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

use super::bson::{Doc, Value};
use crate::common::{EngineError, Result};

/// TLS of the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MongoTls {
    #[default]
    Disabled,
    /// TLS without checking the certificate (`--tlsInsecure`).
    Insecure,
    /// TLS with a certificate valid for the host (public CAs).
    Verify,
}

/// Where and how to log in.
#[derive(Debug, Clone)]
pub struct MongoConnInfo {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: SecretString,
    /// `--authenticationDatabase` (`admin`).
    pub auth_source: String,
    pub tls: MongoTls,
    pub connect_timeout: Duration,
}

impl MongoConnInfo {
    #[must_use]
    pub fn new(host: impl Into<String>, port: u16, user: &str, password: SecretString) -> Self {
        Self {
            host: host.into(),
            port,
            user: user.to_owned(),
            password,
            auth_source: "admin".to_owned(),
            tls: MongoTls::Disabled,
            connect_timeout: Duration::from_secs(10),
        }
    }
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// An authenticated connection.
pub struct MongoClient {
    stream: Box<dyn Stream>,
    next_id: i32,
    /// The reply of `hello` (`setName`, `maxWireVersion`…).
    pub hello: Doc,
}

impl std::fmt::Debug for MongoClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MongoClient").finish_non_exhaustive()
    }
}

const OP_MSG: i32 = 2013;
/// Biggest reply accepted (the server's `maxMessageSizeBytes` is 48 MB).
const MAX_REPLY: usize = 48 * 1024 * 1024;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);

fn io_error(e: &std::io::Error, context: &str) -> EngineError {
    EngineError::from_io(e, context)
}

/// A command that failed on the server (`ok: 0`).
fn command_error(reply: &Doc) -> EngineError {
    let message = reply.str("errmsg").unwrap_or("command failed").to_owned();
    let code = reply.i64("code").unwrap_or(0);
    match code {
        // AuthenticationFailed
        18 => EngineError::Auth(format!("mongodb: {message}")),
        // Unauthorized
        13 => EngineError::PermissionDenied(format!("mongodb: {message}")),
        // NamespaceNotFound
        26 => EngineError::NotFound(format!("mongodb: {message}")),
        // HostUnreachable, NotPrimary…, ExceededTimeLimit, NetworkTimeout
        6 | 7 | 89 | 91 | 189 | 262 | 10107 | 11600 | 11602 | 13435 | 13436 | 50 => {
            EngineError::Network(format!("mongodb: {message}"))
        }
        _ => EngineError::Protocol(format!("mongodb: {message} (code {code})")),
    }
}

impl MongoClient {
    /// Connects, authenticates and returns the client (with the `hello` of the server).
    pub async fn connect(info: &MongoConnInfo) -> Result<Self> {
        let address = format!("{}:{}", info.host, info.port);
        let tcp = tokio::time::timeout(info.connect_timeout, TcpStream::connect(&address))
            .await
            .map_err(|_| EngineError::Timeout(format!("mongodb: connecting to {address}")))?
            .map_err(|e| io_error(&e, &format!("mongodb {address}")))?;
        let _ = tcp.set_nodelay(true);
        let stream: Box<dyn Stream> = match info.tls {
            MongoTls::Disabled => Box::new(tcp),
            tls => Box::new(tls_stream(tcp, &info.host, tls == MongoTls::Insecure).await?),
        };
        let mut client = Self {
            stream,
            next_id: 1,
            hello: Doc::new(),
        };
        let user_ns = format!("{}.{}", info.auth_source, info.user);
        let hello = client
            .run_raw(
                "admin",
                Doc::new()
                    .with("hello", Value::Int32(1))
                    .with("saslSupportedMechs", Value::String(user_ns.clone())),
            )
            .await?;
        let hello = if hello.i64("ok") == Some(1) {
            hello
        } else {
            // Before 4.4.2 (and 5.0): the legacy name.
            client
                .command(
                    "admin",
                    Doc::new()
                        .with("isMaster", Value::Int32(1))
                        .with("saslSupportedMechs", Value::String(user_ns)),
                )
                .await?
        };
        let mechs: Vec<String> = hello
            .get("saslSupportedMechs")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default();
        let mechanism = if mechs.is_empty() || mechs.iter().any(|m| m == "SCRAM-SHA-256") {
            Scram::Sha256
        } else if mechs.iter().any(|m| m == "SCRAM-SHA-1") {
            Scram::Sha1
        } else {
            return Err(EngineError::Auth(format!(
                "mongodb: the user only supports {} (Arka uses SCRAM)",
                mechs.join(", ")
            )));
        };
        client.hello = hello;
        client.authenticate(info, mechanism).await?;
        Ok(client)
    }

    /// The name of the replica set, when the server is a member of one (`--oplog`).
    #[must_use]
    pub fn replica_set(&self) -> Option<&str> {
        self.hello.str("setName")
    }

    /// Runs a command on `db` and returns its reply (`ok: 1`) or the error of the server.
    pub async fn command(&mut self, db: &str, command: Doc) -> Result<Doc> {
        let reply = self.run_raw(db, command).await?;
        if reply.i64("ok") == Some(1) {
            Ok(reply)
        } else {
            Err(command_error(&reply))
        }
    }

    async fn run_raw(&mut self, db: &str, command: Doc) -> Result<Doc> {
        tokio::time::timeout(COMMAND_TIMEOUT, self.exchange(db, command))
            .await
            .map_err(|_| EngineError::Timeout("mongodb: the server did not answer".to_owned()))?
    }

    async fn exchange(&mut self, db: &str, command: Doc) -> Result<Doc> {
        let body = command.with("$db", Value::String(db.to_owned())).encode();
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let total = 16 + 4 + 1 + body.len();
        let mut msg = Vec::with_capacity(total);
        msg.extend(i32::try_from(total).unwrap_or(i32::MAX).to_le_bytes());
        msg.extend(id.to_le_bytes());
        msg.extend(0i32.to_le_bytes());
        msg.extend(OP_MSG.to_le_bytes());
        msg.extend(0u32.to_le_bytes());
        msg.push(0);
        msg.extend(body);
        self.stream
            .write_all(&msg)
            .await
            .map_err(|e| io_error(&e, "mongodb write"))?;
        self.stream
            .flush()
            .await
            .map_err(|e| io_error(&e, "mongodb write"))?;
        let mut header = [0u8; 16];
        self.stream
            .read_exact(&mut header)
            .await
            .map_err(|e| io_error(&e, "mongodb read"))?;
        let len = usize::try_from(i32::from_le_bytes([
            header[0], header[1], header[2], header[3],
        ]))
        .map_err(|_| EngineError::Protocol("mongodb: invalid reply length".to_owned()))?;
        let op = i32::from_le_bytes([header[12], header[13], header[14], header[15]]);
        if !(21..=MAX_REPLY).contains(&len) || op != OP_MSG {
            return Err(EngineError::Protocol(format!(
                "mongodb: unexpected reply (op {op}, {len} bytes)"
            )));
        }
        let mut rest = vec![0u8; len - 16];
        self.stream
            .read_exact(&mut rest)
            .await
            .map_err(|e| io_error(&e, "mongodb read"))?;
        // flags (4), then sections: kind 0 = the body document.
        let mut pos = 4;
        while pos < rest.len() {
            let kind = rest[pos];
            pos += 1;
            let size = rest
                .get(pos..pos + 4)
                .map(|b| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| EngineError::Protocol("mongodb: truncated reply".to_owned()))?;
            let section = rest
                .get(pos..pos + size)
                .ok_or_else(|| EngineError::Protocol("mongodb: truncated reply".to_owned()))?;
            if kind == 0 {
                return Doc::decode(section);
            }
            pos += size;
        }
        Err(EngineError::Protocol(
            "mongodb: a reply without a body".to_owned(),
        ))
    }

    async fn authenticate(&mut self, info: &MongoConnInfo, mechanism: Scram) -> Result<()> {
        let mut nonce = [0u8; 24];
        getrandom::fill(&mut nonce)
            .map_err(|e| EngineError::Internal(format!("random nonce: {e}")))?;
        let nonce = base64::engine::general_purpose::STANDARD.encode(nonce);
        let user = scram_name(&info.user);
        let first_bare = format!("n={user},r={nonce}");
        let start = self
            .command(
                &info.auth_source,
                Doc::new()
                    .with("saslStart", Value::Int32(1))
                    .with("mechanism", Value::String(mechanism.name().to_owned()))
                    .with(
                        "payload",
                        Value::Binary(0, format!("n,,{first_bare}").into_bytes()),
                    )
                    .with(
                        "options",
                        Value::Document(Doc::new().with("skipEmptyExchange", Value::Bool(true))),
                    ),
            )
            .await
            .map_err(auth_error)?;
        let conversation = start
            .get("conversationId")
            .cloned()
            .ok_or_else(|| EngineError::Protocol("mongodb: no SCRAM conversation".to_owned()))?;
        let server_first = String::from_utf8_lossy(
            start
                .get("payload")
                .and_then(Value::as_binary)
                .unwrap_or_default(),
        )
        .into_owned();
        let step = scram_client_final(mechanism, info, &nonce, &first_bare, &server_first)?;
        let reply = self
            .command(
                &info.auth_source,
                Doc::new()
                    .with("saslContinue", Value::Int32(1))
                    .with("conversationId", conversation.clone())
                    .with("payload", Value::Binary(0, step.client_final.into_bytes())),
            )
            .await
            .map_err(auth_error)?;
        let server_final = String::from_utf8_lossy(
            reply
                .get("payload")
                .and_then(Value::as_binary)
                .unwrap_or_default(),
        )
        .into_owned();
        let signature = server_final
            .split(',')
            .find_map(|p| p.strip_prefix("v="))
            .ok_or_else(|| EngineError::Auth("mongodb: SCRAM without server signature".into()))?;
        if signature != step.server_signature {
            return Err(EngineError::Auth(
                "mongodb: the server could not prove it knows the password".to_owned(),
            ));
        }
        if reply.bool("done") != Some(true) {
            let reply = self
                .command(
                    &info.auth_source,
                    Doc::new()
                        .with("saslContinue", Value::Int32(1))
                        .with("conversationId", conversation)
                        .with("payload", Value::Binary(0, Vec::new())),
                )
                .await
                .map_err(auth_error)?;
            if reply.bool("done") != Some(true) {
                return Err(EngineError::Auth(
                    "mongodb: SCRAM did not finish".to_owned(),
                ));
            }
        }
        Ok(())
    }
}

fn auth_error(e: EngineError) -> EngineError {
    match e {
        EngineError::Protocol(m) => EngineError::Auth(m),
        other => other,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scram {
    Sha1,
    Sha256,
}

impl Scram {
    const fn name(self) -> &'static str {
        match self {
            Self::Sha1 => "SCRAM-SHA-1",
            Self::Sha256 => "SCRAM-SHA-256",
        }
    }
}

/// `=` and `,` are escaped in SCRAM names (RFC 5802).
fn scram_name(user: &str) -> String {
    user.replace('=', "=3D").replace(',', "=2C")
}

struct ScramStep {
    client_final: String,
    server_signature: String,
}

macro_rules! scram_hash {
    ($hmac:ident, $pbkdf2:ident, $hash:ty) => {
        fn $hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
            // HMAC accepts keys of any length: `new_from_slice` never fails.
            let Ok(mut mac) = <Hmac<$hash> as KeyInit>::new_from_slice(key) else {
                return Vec::new();
            };
            mac.update(data);
            mac.finalize().into_bytes().to_vec()
        }

        /// PBKDF2 with HMAC (RFC 8018), one block (the length of the hash).
        fn $pbkdf2(password: &[u8], salt: &[u8], rounds: u32) -> Vec<u8> {
            let mut block = salt.to_vec();
            block.extend(1u32.to_be_bytes());
            let mut u = $hmac(password, &block);
            let mut out = u.clone();
            for _ in 1..rounds {
                u = $hmac(password, &u);
                for (o, x) in out.iter_mut().zip(&u) {
                    *o ^= x;
                }
            }
            out
        }
    };
}

scram_hash!(hmac_sha256, pbkdf2_sha256, Sha256);
scram_hash!(hmac_sha1, pbkdf2_sha1, sha1::Sha1);

fn scram_client_final(
    mechanism: Scram,
    info: &MongoConnInfo,
    nonce: &str,
    first_bare: &str,
    server_first: &str,
) -> Result<ScramStep> {
    let field = |k: &str| {
        server_first
            .split(',')
            .find_map(|p| p.strip_prefix(k))
            .map(str::to_owned)
    };
    let (Some(server_nonce), Some(salt), Some(rounds)) = (field("r="), field("s="), field("i="))
    else {
        return Err(EngineError::Auth(format!(
            "mongodb: unexpected SCRAM challenge ({})",
            server_first.chars().take(40).collect::<String>()
        )));
    };
    if !server_nonce.starts_with(nonce) {
        return Err(EngineError::Auth(
            "mongodb: SCRAM nonce mismatch".to_owned(),
        ));
    }
    let salt = base64::engine::general_purpose::STANDARD
        .decode(salt)
        .map_err(|_| EngineError::Auth("mongodb: invalid SCRAM salt".to_owned()))?;
    let rounds: u32 = rounds
        .parse()
        .ok()
        .filter(|r| *r >= 1 && *r <= 10_000_000)
        .ok_or_else(|| EngineError::Auth("mongodb: invalid SCRAM iterations".to_owned()))?;
    let without_proof = format!("c=biws,r={server_nonce}");
    let auth_message = format!("{first_bare},{server_first},{without_proof}");
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let (proof, server_signature) = match mechanism {
        Scram::Sha256 => {
            let salted = pbkdf2_sha256(info.password.expose_secret().as_bytes(), &salt, rounds);
            let client_key = hmac_sha256(&salted, b"Client Key");
            let stored = Sha256::digest(&client_key).to_vec();
            let signature = hmac_sha256(&stored, auth_message.as_bytes());
            let proof: Vec<u8> = client_key
                .iter()
                .zip(&signature)
                .map(|(a, b)| a ^ b)
                .collect();
            let server_key = hmac_sha256(&salted, b"Server Key");
            (proof, hmac_sha256(&server_key, auth_message.as_bytes()))
        }
        Scram::Sha1 => {
            // MongoDB hashes the password first: md5("<user>:mongo:<password>") in hex.
            let digest = <md5::Md5 as md5::Digest>::digest(
                format!("{}:mongo:{}", info.user, info.password.expose_secret()).as_bytes(),
            );
            let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
            let salted = pbkdf2_sha1(hex.as_bytes(), &salt, rounds);
            let client_key = hmac_sha1(&salted, b"Client Key");
            let stored = <sha1::Sha1 as sha1::Digest>::digest(&client_key).to_vec();
            let signature = hmac_sha1(&stored, auth_message.as_bytes());
            let proof: Vec<u8> = client_key
                .iter()
                .zip(&signature)
                .map(|(a, b)| a ^ b)
                .collect();
            let server_key = hmac_sha1(&salted, b"Server Key");
            (proof, hmac_sha1(&server_key, auth_message.as_bytes()))
        }
    };
    Ok(ScramStep {
        client_final: format!("{without_proof},p={}", b64(&proof)),
        server_signature: b64(&server_signature),
    })
}

async fn tls_stream(
    tcp: TcpStream,
    host: &str,
    insecure: bool,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>> {
    use rustls::pki_types::ServerName;
    let _ = rustls::crypto::ring::default_provider().install_default();
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let config = if insecure {
        rustls::ClientConfig::builder()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate::new()?))
            .with_no_client_auth()
    } else {
        rustls::ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth()
    };
    let name = ServerName::try_from(host.to_owned())
        .map_err(|_| EngineError::InvalidInput(format!("mongodb: invalid TLS name {host}")))?;
    tokio_rustls::TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await
        .map_err(|e| EngineError::Tls(format!("mongodb: {e}")))
}

/// `--tlsInsecure`: the signatures are still checked, the certificate is not.
#[derive(Debug)]
struct AnyCertificate {
    provider: Arc<rustls::crypto::CryptoProvider>,
}

impl AnyCertificate {
    fn new() -> Result<Self> {
        Ok(Self {
            provider: Arc::new(rustls::crypto::ring::default_provider()),
        })
    }
}

impl rustls::client::danger::ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &rustls::pki_types::CertificateDer<'_>,
        _intermediates: &[rustls::pki_types::CertificateDer<'_>],
        _server_name: &rustls::pki_types::ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scram_sha256_matches_rfc7677() {
        // RFC 7677 §3: user "user", password "pencil".
        let info = MongoConnInfo::new("h", 1, "user", SecretString::from("pencil"));
        let step = scram_client_final(
            Scram::Sha256,
            &info,
            "rOprNGfwEbeRWgbNEkqO",
            "n=user,r=rOprNGfwEbeRWgbNEkqO",
            "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096",
        )
        .unwrap();
        assert_eq!(
            step.client_final,
            "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
             p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ="
        );
        assert_eq!(
            step.server_signature,
            "6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="
        );
        assert!(
            scram_client_final(
                Scram::Sha256,
                &info,
                "abc",
                "n=user,r=abc",
                "r=zzz,s=AA==,i=1"
            )
            .is_err(),
            "the server nonce must extend ours"
        );
    }

    #[test]
    fn names_are_escaped() {
        assert_eq!(scram_name("a=b,c"), "a=3Db=2Cc");
    }

    #[test]
    fn server_errors_are_classified() {
        let e = |code, msg: &str| {
            command_error(
                &Doc::new()
                    .with("ok", Value::Double(0.0))
                    .with("code", Value::Int32(code))
                    .with("errmsg", Value::String(msg.into())),
            )
        };
        assert!(matches!(e(18, "bad"), EngineError::Auth(_)));
        assert!(matches!(e(13, "no"), EngineError::PermissionDenied(_)));
        assert!(e(89, "timeout").is_transient());
    }
}
