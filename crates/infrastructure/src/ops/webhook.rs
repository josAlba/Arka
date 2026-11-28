//! [`WebhookClient`] (RF-21): `POST <url>` with a JSON body over HTTP/1.1, plain or TLS
//! (rustls with the Mozilla roots, the same stack as the connectors). Small on purpose: one
//! request, no redirects, a timeout, and the URL (which usually carries a token) never logged.
//!
//! Body: `{ app, version, host, event, level, title, body, text, count, occurredAt, target }`
//! (`text` = `title — body`, which Slack, Mattermost and Discord-compatible hooks show as is).

use std::sync::Arc;
use std::time::Duration;

use arka_application::ops::ports::{NotifyError, WebhookClient, WebhookMessage};
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};
use serde_json::json;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;

/// The parts of the URL the request needs.
struct Target {
    tls: bool,
    host: String,
    port: u16,
    /// Path and query (`/hooks/abc?x=1`).
    path: String,
}

fn parse(url: &str) -> Result<Target, NotifyError> {
    let invalid = || NotifyError::InvalidUrl("expected http(s)://host[:port]/path".into());
    let (scheme, rest) = url.trim().split_once("://").ok_or_else(invalid)?;
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "https" => true,
        "http" => false,
        _ => return Err(invalid()),
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (authority, tail) = rest.split_at(end);
    let tail = tail.split('#').next().unwrap_or_default();
    // Credentials in the URL are not supported by this client (nor needed by webhooks).
    let host_port = authority.rsplit('@').next().unwrap_or_default();
    let (host, port) = if let Some(v6) = host_port.strip_prefix('[') {
        let (h, p) = v6.split_once(']').ok_or_else(invalid)?;
        (h.to_owned(), p.strip_prefix(':'))
    } else {
        match host_port.rsplit_once(':') {
            Some((h, p)) => (h.to_owned(), Some(p)),
            None => (host_port.to_owned(), None),
        }
    };
    if host.is_empty() {
        return Err(invalid());
    }
    let port = match port {
        Some(p) => p.parse().map_err(|_| invalid())?,
        None if tls => 443,
        None => 80,
    };
    let path = if tail.is_empty() {
        "/".to_owned()
    } else if tail.starts_with('?') {
        format!("/{tail}")
    } else {
        tail.to_owned()
    };
    Ok(Target {
        tls,
        host,
        port,
        path,
    })
}

/// The JSON body of a message.
#[must_use]
pub fn body(message: &WebhookMessage) -> String {
    let n = &message.notification;
    let target = n.target.map(|t| {
        let (kind, id) = t.parts();
        json!({ "kind": kind, "id": id })
    });
    json!({
        "app": "Arka",
        "version": env!("CARGO_PKG_VERSION"),
        "host": message.host,
        "event": if message.test { "test" } else { n.kind.as_str() },
        "level": n.level.as_str(),
        "title": n.title,
        "body": n.body,
        "text": format!("{} — {}", n.title, n.body),
        "count": n.count,
        "occurredAt": n.occurred_at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "target": target,
    })
    .to_string()
}

fn tls_config() -> Result<Arc<rustls::ClientConfig>, NotifyError> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| NotifyError::Unavailable(e.to_string()))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(Arc::new(config))
}

async fn exchange<S: AsyncRead + AsyncWrite + Unpin>(
    stream: &mut S,
    target: &Target,
    payload: &str,
) -> Result<u16, NotifyError> {
    let host_header = if target.host.contains(':') {
        format!("[{}]", target.host)
    } else {
        target.host.clone()
    };
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: Arka/{}\r\n\
         Content-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{payload}",
        target.path,
        env!("CARGO_PKG_VERSION"),
        payload.len()
    );
    let unreachable = |e: std::io::Error| NotifyError::Unreachable(e.to_string());
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(unreachable)?;
    stream.flush().await.map_err(unreachable)?;
    // Only the status line matters.
    let mut head = Vec::with_capacity(256);
    let mut byte = [0u8; 1];
    while head.len() < 1024 && !head.ends_with(b"\r\n") {
        match stream.read(&mut byte).await.map_err(unreachable)? {
            0 => break,
            _ => head.push(byte[0]),
        }
    }
    let line = String::from_utf8_lossy(&head);
    let status = line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| NotifyError::Unreachable("not an HTTP answer".into()))?;
    if (200..300).contains(&status) {
        Ok(status)
    } else {
        Err(NotifyError::Rejected(status))
    }
}

/// See the module docs.
#[derive(Debug, Clone, Copy)]
pub struct HttpWebhookClient {
    timeout: Duration,
}

impl Default for HttpWebhookClient {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(10),
        }
    }
}

impl HttpWebhookClient {
    #[must_use]
    pub const fn with_timeout(timeout: Duration) -> Self {
        Self { timeout }
    }

    async fn send(&self, url: &SecretString, payload: String) -> Result<u16, NotifyError> {
        let target = parse(url.expose_secret())?;
        let tcp = TcpStream::connect((target.host.as_str(), target.port))
            .await
            .map_err(|e| NotifyError::Unreachable(format!("{}: {e}", target.host)))?;
        if target.tls {
            let server = rustls::pki_types::ServerName::try_from(target.host.clone())
                .map_err(|e| NotifyError::InvalidUrl(e.to_string()))?;
            let connector = tokio_rustls::TlsConnector::from(tls_config()?);
            let mut tls = connector
                .connect(server, tcp)
                .await
                .map_err(|e| NotifyError::Unreachable(format!("TLS: {e}")))?;
            exchange(&mut tls, &target, &payload).await
        } else {
            let mut tcp = tcp;
            exchange(&mut tcp, &target, &payload).await
        }
    }
}

#[async_trait]
impl WebhookClient for HttpWebhookClient {
    async fn post(&self, url: &SecretString, message: &WebhookMessage) -> Result<u16, NotifyError> {
        let payload = body(message);
        tokio::time::timeout(self.timeout, self.send(url, payload))
            .await
            .map_err(|_| NotifyError::Timeout)?
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use arka_application::ops::ports::{
        Notification, NotificationKind, NotificationLevel, NotificationTarget,
    };
    use arka_domain::shared::RunId;
    use chrono::Utc;
    use tokio::io::{AsyncBufReadExt, BufReader};
    use tokio::net::TcpListener;

    use super::*;

    fn message() -> WebhookMessage {
        WebhookMessage {
            host: "Mac mini".into(),
            notification: Notification {
                kind: NotificationKind::RunFailed,
                level: NotificationLevel::Error,
                title: "Copia fallida: shop".into(),
                body: "web-01 · timeout".into(),
                target: Some(NotificationTarget::Run(RunId::new())),
                count: 1,
                occurred_at: Utc::now(),
            },
            test: false,
        }
    }

    /// A one-shot HTTP server: answers `status` and hands back the request it got.
    async fn server(status: &'static str) -> (u16, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let task = tokio::spawn(async move {
            let (socket, _) = listener.accept().await.unwrap();
            let mut reader = BufReader::new(socket);
            let mut head = String::new();
            let mut length = 0usize;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).await.unwrap();
                if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = v.trim().parse().unwrap();
                }
                head.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0u8; length];
            reader.read_exact(&mut body).await.unwrap();
            let mut socket = reader.into_inner();
            socket
                .write_all(format!("HTTP/1.1 {status}\r\nContent-Length: 0\r\n\r\n").as_bytes())
                .await
                .unwrap();
            format!("{head}{}", String::from_utf8(body).unwrap())
        });
        (port, task)
    }

    #[tokio::test]
    async fn posts_json_to_a_local_server() {
        let (port, request) = server("204 No Content").await;
        let url = SecretString::from(format!("http://127.0.0.1:{port}/hooks/T0K3N?x=1"));
        let status = HttpWebhookClient::default()
            .post(&url, &message())
            .await
            .unwrap();
        assert_eq!(status, 204);
        let request = request.await.unwrap();
        assert!(
            request.starts_with("POST /hooks/T0K3N?x=1 HTTP/1.1\r\n"),
            "{request}"
        );
        assert!(request.contains("Content-Type: application/json"));
        let json: serde_json::Value =
            serde_json::from_str(request.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        assert_eq!(json["event"], "runFailed");
        assert_eq!(json["level"], "error");
        assert_eq!(json["host"], "Mac mini");
        assert_eq!(json["target"]["kind"], "run");
        assert_eq!(json["text"], "Copia fallida: shop — web-01 · timeout");
    }

    #[tokio::test]
    async fn a_rejection_or_no_server_is_an_error() {
        let (port, _request) = server("404 Not Found").await;
        let url = SecretString::from(format!("http://127.0.0.1:{port}/x"));
        let mut test = message();
        test.test = true;
        assert_eq!(
            HttpWebhookClient::default().post(&url, &test).await,
            Err(NotifyError::Rejected(404))
        );
        // Nobody listens.
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = closed.local_addr().unwrap().port();
        drop(closed);
        let url = SecretString::from(format!("http://127.0.0.1:{port}/x"));
        assert!(matches!(
            HttpWebhookClient::default().post(&url, &message()).await,
            Err(NotifyError::Unreachable(_))
        ));
        // A server that never answers.
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = silent.local_addr().unwrap().port();
        let url = SecretString::from(format!("http://127.0.0.1:{port}/x"));
        assert_eq!(
            HttpWebhookClient::with_timeout(Duration::from_millis(200))
                .post(&url, &message())
                .await,
            Err(NotifyError::Timeout)
        );
        drop(silent);
    }

    #[test]
    fn urls_are_parsed() {
        let t = parse("https://hooks.slack.com/services/A/B").unwrap();
        assert!(t.tls && t.port == 443 && t.host == "hooks.slack.com");
        assert_eq!(t.path, "/services/A/B");
        let t = parse("http://[::1]:8080?x=1").unwrap();
        assert_eq!(
            (t.host.as_str(), t.port, t.path.as_str()),
            ("::1", 8080, "/?x=1")
        );
        assert!(parse("ftp://x").is_err());
        assert!(parse("https://:80/").is_err());
        let json: serde_json::Value = serde_json::from_str(&body(&message())).unwrap();
        assert_eq!(json["count"], 1);
    }
}
