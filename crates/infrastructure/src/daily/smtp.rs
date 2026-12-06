//! [`EmailSender`] over SMTP (SDD §10.14): a minimal client on the same rustls (ring) stack as
//! the webhook and the connectors — `lettre` is not in the dependency tree. One message per
//! connection: `EHLO` → `STARTTLS` (or TLS from the first byte) → `AUTH PLAIN`/`LOGIN` →
//! `MAIL FROM` → `RCPT TO` → `DATA` → `QUIT`.
//!
//! - TLS is required unless the user turns it off explicitly ([`EmailSecurity::None`]); with
//!   `StartTls` a server that does not offer `STARTTLS` is refused (no silent downgrade).
//! - The certificate is checked against the Mozilla roots (and, in tests, extra roots).
//! - Header injection is impossible: addresses are validated and subjects lose their line
//!   breaks; bodies are sent as base64 UTF-8 (text and, if any, HTML in
//!   `multipart/alternative`).

use arka_time::Timestamp;
use std::sync::Arc;
use std::time::Duration;

use arka_application::daily::ports::{
    EmailError, EmailMessage, EmailSecurity, EmailSender, SmtpConfig,
};
use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use secrecy::ExposeSecret;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;

/// Each step (connect, a reply) waits at most this long.
const STEP_TIMEOUT: Duration = Duration::from_secs(20);
/// Longest reply line accepted.
const MAX_REPLY: usize = 64 * 1024;

enum Conn {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
    /// Only while upgrading.
    Gone,
}

impl Conn {
    async fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(s) => s.read(buf).await,
            Self::Tls(s) => s.read(buf).await,
            Self::Gone => Err(std::io::ErrorKind::NotConnected.into()),
        }
    }

    async fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        match self {
            Self::Plain(s) => s.write_all(data).await,
            Self::Tls(s) => {
                s.write_all(data).await?;
                s.flush().await
            }
            Self::Gone => Err(std::io::ErrorKind::NotConnected.into()),
        }
    }
}

/// A reply: its code and its lines (without the code).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reply {
    code: u16,
    lines: Vec<String>,
}

impl Reply {
    fn text(&self) -> String {
        self.lines.join(" ")
    }

    fn has_extension(&self, name: &str) -> bool {
        self.lines.iter().any(|l| {
            l.split_whitespace()
                .next()
                .is_some_and(|w| w.eq_ignore_ascii_case(name))
        })
    }

    fn auth_methods(&self) -> Vec<String> {
        self.lines
            .iter()
            .filter_map(|l| {
                let mut words = l.split_whitespace();
                let first = words.next()?;
                first
                    .eq_ignore_ascii_case("AUTH")
                    .then(|| words.map(str::to_ascii_uppercase).collect::<Vec<_>>())
            })
            .flatten()
            .collect()
    }
}

struct Session {
    conn: Conn,
    buf: Vec<u8>,
}

fn io_err(e: &std::io::Error) -> EmailError {
    if e.kind() == std::io::ErrorKind::TimedOut {
        EmailError::Timeout
    } else {
        EmailError::Connect(e.to_string())
    }
}

async fn timed<T>(
    future: impl std::future::Future<Output = Result<T, EmailError>>,
) -> Result<T, EmailError> {
    tokio::time::timeout(STEP_TIMEOUT, future)
        .await
        .map_err(|_| EmailError::Timeout)?
}

impl Session {
    async fn line(&mut self) -> Result<String, EmailError> {
        loop {
            if let Some(end) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let line: Vec<u8> = self.buf.drain(..end + 2).take(end).collect();
                return Ok(String::from_utf8_lossy(&line).into_owned());
            }
            if self.buf.len() > MAX_REPLY {
                return Err(EmailError::Connect("reply too long".into()));
            }
            let mut chunk = [0u8; 4096];
            let n = self.conn.read(&mut chunk).await.map_err(|e| io_err(&e))?;
            if n == 0 {
                return Err(EmailError::Connect(
                    "the server closed the connection".into(),
                ));
            }
            self.buf.extend_from_slice(&chunk[..n]);
        }
    }

    async fn reply(&mut self) -> Result<Reply, EmailError> {
        timed(async {
            let mut lines = Vec::new();
            loop {
                let line = self.line().await?;
                let code: u16 = line
                    .get(..3)
                    .and_then(|c| c.parse().ok())
                    .ok_or_else(|| EmailError::Connect(format!("not SMTP: {line}")))?;
                let more = line.as_bytes().get(3) == Some(&b'-');
                lines.push(line.get(4..).unwrap_or("").to_owned());
                if !more {
                    return Ok(Reply { code, lines });
                }
            }
        })
        .await
    }

    async fn send(&mut self, line: &str) -> Result<(), EmailError> {
        let data = format!("{line}\r\n");
        timed(async {
            self.conn
                .write_all(data.as_bytes())
                .await
                .map_err(|e| io_err(&e))
        })
        .await
    }

    /// Sends `line` and expects a reply in `ok`.
    async fn command(&mut self, line: &str, ok: &[u16]) -> Result<Reply, EmailError> {
        self.send(line).await?;
        expect(self.reply().await?, ok)
    }

    async fn upgrade(
        &mut self,
        tls: &tokio_rustls::TlsConnector,
        host: &str,
    ) -> Result<(), EmailError> {
        if !self.buf.is_empty() {
            return Err(EmailError::Tls("data before the TLS handshake".into()));
        }
        let Conn::Plain(tcp) = std::mem::replace(&mut self.conn, Conn::Gone) else {
            return Err(EmailError::Tls("already encrypted".into()));
        };
        let name = server_name(host)?;
        let stream = timed(async {
            tls.connect(name, tcp)
                .await
                .map_err(|e| EmailError::Tls(e.to_string()))
        })
        .await?;
        self.conn = Conn::Tls(Box::new(stream));
        Ok(())
    }
}

fn expect(reply: Reply, ok: &[u16]) -> Result<Reply, EmailError> {
    if ok.contains(&reply.code) {
        Ok(reply)
    } else {
        Err(EmailError::Rejected {
            code: reply.code,
            message: reply.text(),
        })
    }
}

fn server_name(host: &str) -> Result<rustls::pki_types::ServerName<'static>, EmailError> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    rustls::pki_types::ServerName::try_from(bare.to_owned())
        .map_err(|e| EmailError::Invalid(format!("host '{host}': {e}")))
}

/// `=?UTF-8?B?…?=` for a non-ASCII header value; line breaks become spaces.
#[must_use]
pub fn encode_header(value: &str) -> String {
    let clean: String = value
        .chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect();
    if clean.is_ascii() {
        clean
    } else {
        format!("=?UTF-8?B?{}?=", B64.encode(clean.as_bytes()))
    }
}

/// Base64 in lines of 76 characters.
fn base64_lines(data: &str) -> String {
    let encoded = B64.encode(data.as_bytes());
    let mut out = String::with_capacity(encoded.len() + encoded.len() / 76 * 2 + 2);
    for chunk in encoded.as_bytes().chunks(76) {
        out.push_str(&String::from_utf8_lossy(chunk));
        out.push_str("\r\n");
    }
    out
}

/// The whole message (headers and body) with CRLF line ends, before dot-stuffing.
#[must_use]
pub fn render_message(from: &str, message: &EmailMessage, helo: &str, date: Timestamp) -> String {
    let id = uuid::Uuid::now_v7().simple().to_string();
    let mut out = String::new();
    out.push_str(&format!("From: Arka <{from}>\r\n"));
    out.push_str(&format!("To: {}\r\n", message.to.join(", ")));
    out.push_str(&format!("Subject: {}\r\n", encode_header(&message.subject)));
    out.push_str(&format!(
        "Date: {}\r\n",
        date.strftime("%a, %d %b %Y %H:%M:%S %z")
    ));
    out.push_str(&format!("Message-ID: <{id}@{helo}>\r\n"));
    out.push_str("MIME-Version: 1.0\r\n");
    out.push_str("X-Mailer: Arka\r\n");
    match &message.html {
        None => {
            out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
            out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
            out.push_str(&base64_lines(&message.text));
        }
        Some(html) => {
            let boundary = format!("arka-{id}");
            out.push_str(&format!(
                "Content-Type: multipart/alternative; boundary=\"{boundary}\"\r\n\r\n"
            ));
            for (kind, body) in [("text/plain", &message.text), ("text/html", html)] {
                out.push_str(&format!("--{boundary}\r\n"));
                out.push_str(&format!("Content-Type: {kind}; charset=utf-8\r\n"));
                out.push_str("Content-Transfer-Encoding: base64\r\n\r\n");
                out.push_str(&base64_lines(body));
            }
            out.push_str(&format!("--{boundary}--\r\n"));
        }
    }
    out
}

/// A line starting with `.` gets another one (RFC 5321 §4.5.2). Base64 never starts a line
/// with a dot, but headers might.
fn dot_stuff(data: &str) -> String {
    data.split("\r\n")
        .map(|l| {
            if l.starts_with('.') {
                format!(".{l}")
            } else {
                l.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join("\r\n")
}

/// The SMTP client.
#[derive(Clone)]
pub struct SmtpEmailSender {
    tls: tokio_rustls::TlsConnector,
}

impl std::fmt::Debug for SmtpEmailSender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SmtpEmailSender").finish_non_exhaustive()
    }
}

impl SmtpEmailSender {
    /// With the Mozilla roots.
    pub fn new() -> Result<Self, EmailError> {
        Self::with_roots(&[])
    }

    /// With extra trusted roots (DER), for tests against a local server.
    pub fn with_roots(
        extra: &[rustls::pki_types::CertificateDer<'static>],
    ) -> Result<Self, EmailError> {
        let mut roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        for cert in extra {
            roots
                .add(cert.clone())
                .map_err(|e| EmailError::Tls(e.to_string()))?;
        }
        let config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .map_err(|e| EmailError::Tls(e.to_string()))?
        .with_root_certificates(roots)
        .with_no_client_auth();
        Ok(Self {
            tls: tokio_rustls::TlsConnector::from(Arc::new(config)),
        })
    }

    async fn deliver(&self, config: &SmtpConfig, message: &EmailMessage) -> Result<(), EmailError> {
        if message.to.is_empty() {
            return Err(EmailError::Invalid("no recipients".into()));
        }
        let bad = |a: &str| a.chars().any(|c| c.is_control() || c == '<' || c == '>');
        if bad(&config.from) || message.to.iter().any(|a| bad(a)) {
            return Err(EmailError::Invalid("invalid address".into()));
        }
        let tcp = timed(async {
            TcpStream::connect((config.host.as_str(), config.port))
                .await
                .map_err(|e| EmailError::Connect(e.to_string()))
        })
        .await?;
        let mut s = Session {
            conn: Conn::Plain(tcp),
            buf: Vec::new(),
        };
        if config.security == EmailSecurity::Tls {
            s.upgrade(&self.tls, &config.host).await?;
        }
        expect(s.reply().await?, &[220])?;
        let mut ehlo = s.command(&format!("EHLO {}", config.helo), &[250]).await?;
        if config.security == EmailSecurity::StartTls {
            if !ehlo.has_extension("STARTTLS") {
                return Err(EmailError::Tls(
                    "the server does not offer STARTTLS (TLS is required)".into(),
                ));
            }
            s.command("STARTTLS", &[220]).await?;
            s.upgrade(&self.tls, &config.host).await?;
            ehlo = s.command(&format!("EHLO {}", config.helo), &[250]).await?;
        }
        if let (Some(user), Some(password)) = (&config.user, &config.password) {
            let methods = ehlo.auth_methods();
            let auth = if methods.iter().any(|m| m == "PLAIN") {
                let token = B64.encode(format!("\0{user}\0{}", password.expose_secret()));
                s.send(&format!("AUTH PLAIN {token}")).await?;
                s.reply().await?
            } else if methods.iter().any(|m| m == "LOGIN") {
                s.command("AUTH LOGIN", &[334]).await?;
                s.command(&B64.encode(user), &[334]).await?;
                s.send(&B64.encode(password.expose_secret())).await?;
                s.reply().await?
            } else {
                return Err(EmailError::Auth(
                    "the server offers no PLAIN or LOGIN authentication".into(),
                ));
            };
            if auth.code != 235 {
                return Err(EmailError::Auth(format!("{} {}", auth.code, auth.text())));
            }
        }
        s.command(&format!("MAIL FROM:<{}>", config.from), &[250])
            .await?;
        for to in &message.to {
            s.command(&format!("RCPT TO:<{to}>"), &[250, 251]).await?;
        }
        s.command("DATA", &[354]).await?;
        let body = dot_stuff(&render_message(
            &config.from,
            message,
            &config.helo,
            Timestamp::now(),
        ));
        let data = format!("{}\r\n.\r\n", body.trim_end_matches("\r\n"));
        timed(async {
            s.conn
                .write_all(data.as_bytes())
                .await
                .map_err(|e| io_err(&e))
        })
        .await?;
        expect(s.reply().await?, &[250])?;
        // A failed QUIT does not undo a delivered message.
        let _ = s.command("QUIT", &[221]).await;
        Ok(())
    }
}

#[async_trait]
impl EmailSender for SmtpEmailSender {
    async fn send(&self, config: &SmtpConfig, message: &EmailMessage) -> Result<(), EmailError> {
        let result = self.deliver(config, message).await;
        if let Err(e) = &result {
            tracing::warn!(host = %config.host, port = config.port, error = %e, "e-mail not sent");
        }
        result
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    use secrecy::SecretString;
    use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncWrite, BufReader};
    use tokio::net::TcpListener;

    use super::*;

    /// A self-signed certificate for `localhost` / `127.0.0.1`, only for these tests.
    const CERT: &str = include_str!("fixtures/smtp-test.crt");
    const KEY: &str = include_str!("fixtures/smtp-test.key");

    #[derive(Debug, Clone, Copy)]
    struct Behaviour {
        starttls: bool,
        implicit_tls: bool,
        reject_rcpt: bool,
        reject_auth: bool,
    }

    const NORMAL: Behaviour = Behaviour {
        starttls: true,
        implicit_tls: false,
        reject_rcpt: false,
        reject_auth: false,
    };

    fn acceptor() -> tokio_rustls::TlsAcceptor {
        let certs = vec![CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap()];
        let key = PrivateKeyDer::from_pem_slice(KEY.as_bytes()).unwrap();
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
        tokio_rustls::TlsAcceptor::from(Arc::new(config))
    }

    /// One SMTP conversation; returns the transcript (commands, `AUTH` decoded, the data).
    async fn talk<S: AsyncRead + AsyncWrite + Unpin>(
        stream: S,
        b: Behaviour,
        secure: bool,
        transcript: &mut Vec<String>,
    ) -> Option<S> {
        let mut io = BufReader::new(stream);
        if !secure || b.implicit_tls {
            io.get_mut().write_all(b"220 fake ESMTP\r\n").await.ok()?;
        }
        let mut in_data = false;
        let mut data = String::new();
        loop {
            let mut line = String::new();
            if io.read_line(&mut line).await.ok()? == 0 {
                return None;
            }
            let line = line.trim_end_matches("\r\n").to_owned();
            if in_data {
                if line == "." {
                    in_data = false;
                    transcript.push(format!("DATA:{data}"));
                    io.get_mut().write_all(b"250 queued\r\n").await.ok()?;
                } else {
                    data.push_str(&line);
                    data.push('\n');
                }
                continue;
            }
            transcript.push(line.clone());
            let upper = line.to_ascii_uppercase();
            let answer: &[u8] = if upper.starts_with("EHLO") {
                if b.starttls && !secure {
                    b"250-fake\r\n250-STARTTLS\r\n250 AUTH PLAIN LOGIN\r\n"
                } else {
                    b"250-fake\r\n250-SIZE 1000000\r\n250 AUTH PLAIN LOGIN\r\n"
                }
            } else if upper == "STARTTLS" {
                io.get_mut().write_all(b"220 go ahead\r\n").await.ok()?;
                return Some(io.into_inner());
            } else if let Some(token) = line.strip_prefix("AUTH PLAIN ") {
                let decoded = B64.decode(token).unwrap();
                transcript.push(format!(
                    "PLAIN:{}",
                    String::from_utf8_lossy(&decoded).replace('\0', "|")
                ));
                if b.reject_auth {
                    b"535 bad credentials\r\n"
                } else {
                    b"235 ok\r\n"
                }
            } else if upper.starts_with("MAIL FROM") {
                b"250 ok\r\n"
            } else if upper.starts_with("RCPT TO") {
                if b.reject_rcpt {
                    b"550 no such user\r\n"
                } else {
                    b"250 ok\r\n"
                }
            } else if upper == "DATA" {
                in_data = true;
                b"354 go\r\n"
            } else if upper == "QUIT" {
                io.get_mut().write_all(b"221 bye\r\n").await.ok()?;
                return None;
            } else {
                b"500 what\r\n"
            };
            io.get_mut().write_all(answer).await.ok()?;
        }
    }

    async fn fake_smtp(b: Behaviour) -> (u16, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut transcript = Vec::new();
            if b.implicit_tls {
                let tls = acceptor().accept(tcp).await.unwrap();
                talk(tls, b, true, &mut transcript).await;
            } else if let Some(tcp) = talk(tcp, b, false, &mut transcript).await {
                let mut tls = acceptor().accept(tcp).await.unwrap();
                tls.write_all(b"").await.unwrap();
                talk(tls, b, true, &mut transcript).await;
            }
            transcript
        });
        (port, task)
    }

    fn config(port: u16, security: EmailSecurity) -> SmtpConfig {
        SmtpConfig {
            host: "localhost".into(),
            port,
            security,
            user: Some("ana".into()),
            password: Some(SecretString::from("app-pass")),
            from: "arka@example.com".into(),
            helo: "mac-mini".into(),
        }
    }

    fn message() -> EmailMessage {
        EmailMessage {
            to: vec!["ana@example.com".into(), "ops@example.com".into()],
            subject: "Arka · informe".into(),
            text: "Hola\n.línea con punto\n".into(),
            html: Some("<p>Hola</p>".into()),
        }
    }

    fn sender() -> SmtpEmailSender {
        let cert = CertificateDer::from_pem_slice(CERT.as_bytes()).unwrap();
        SmtpEmailSender::with_roots(&[cert]).unwrap()
    }

    #[tokio::test]
    async fn starttls_auth_and_data() {
        let (port, server) = fake_smtp(NORMAL).await;
        sender()
            .send(&config(port, EmailSecurity::StartTls), &message())
            .await
            .unwrap();
        let t = server.await.unwrap();
        assert_eq!(t[0], "EHLO mac-mini");
        assert_eq!(t[1], "STARTTLS");
        assert_eq!(t[2], "EHLO mac-mini", "again, encrypted");
        assert!(t.contains(&"PLAIN:|ana|app-pass".to_owned()), "{t:?}");
        assert!(t.contains(&"RCPT TO:<ops@example.com>".to_owned()));
        let data = t.iter().find(|l| l.starts_with("DATA:")).unwrap();
        assert!(data.contains("Subject: =?UTF-8?B?"), "{data}");
        assert!(data.contains("multipart/alternative"));
        assert!(
            !data.contains("app-pass"),
            "the password never goes in the message"
        );
    }

    #[tokio::test]
    async fn implicit_tls() {
        let (port, server) = fake_smtp(Behaviour {
            implicit_tls: true,
            ..NORMAL
        })
        .await;
        sender()
            .send(&config(port, EmailSecurity::Tls), &message())
            .await
            .unwrap();
        let t = server.await.unwrap();
        assert!(t.iter().any(|l| l.starts_with("DATA:")));
    }

    #[tokio::test]
    async fn no_silent_downgrade_without_starttls() {
        let (port, server) = fake_smtp(Behaviour {
            starttls: false,
            ..NORMAL
        })
        .await;
        let err = sender()
            .send(&config(port, EmailSecurity::StartTls), &message())
            .await
            .unwrap_err();
        assert!(matches!(err, EmailError::Tls(_)), "{err:?}");
        drop(server);
    }

    #[tokio::test]
    async fn an_untrusted_certificate_is_refused() {
        let (port, server) = fake_smtp(NORMAL).await;
        let err = SmtpEmailSender::new()
            .unwrap()
            .send(&config(port, EmailSecurity::StartTls), &message())
            .await
            .unwrap_err();
        assert!(matches!(err, EmailError::Tls(_)), "{err:?}");
        drop(server);
    }

    #[tokio::test]
    async fn rejections_are_reported() {
        let (port, server) = fake_smtp(Behaviour {
            reject_auth: true,
            ..NORMAL
        })
        .await;
        let err = sender()
            .send(&config(port, EmailSecurity::StartTls), &message())
            .await
            .unwrap_err();
        assert!(matches!(err, EmailError::Auth(_)), "{err:?}");
        drop(server);
        let (port, server) = fake_smtp(Behaviour {
            reject_rcpt: true,
            ..NORMAL
        })
        .await;
        let err = sender()
            .send(&config(port, EmailSecurity::StartTls), &message())
            .await
            .unwrap_err();
        assert_eq!(err.code(), "email_rejected");
        drop(server);
        let err = sender()
            .send(&config(1, EmailSecurity::StartTls), &message())
            .await
            .unwrap_err();
        assert_eq!(err.code(), "email_connect");
    }

    #[test]
    fn headers_and_dot_stuffing() {
        assert_eq!(encode_header("Hola\r\nBcc: x"), "Hola  Bcc: x");
        assert!(encode_header("Informe · semana").starts_with("=?UTF-8?B?"));
        assert_eq!(dot_stuff("a\r\n.b\r\n..c"), "a\r\n..b\r\n...c");
        let m = render_message("a@b.c", &message(), "h", Timestamp::now());
        assert!(m.contains("From: Arka <a@b.c>\r\n"));
        assert!(m.lines().all(|l| l.len() <= 998));
    }
}
