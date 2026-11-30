//! A small HTTP/1.1 client over TLS (rustls with `ring` and the Mozilla roots, the stack the
//! other engines already use) for the cloud destinations. HTTP/1.1 only, no redirects, no
//! proxies: S3 and WebDAV need none of them.
//!
//! - Keep-alive: an idle connection is reused for the next request to the same origin for a
//!   short while (S3 closes idle connections after ~20 s).
//! - Every request has a deadline for its response head and honours a cancellation token.
//! - Bodies are streamed both ways: uploads from a file in 64 KiB chunks, downloads as an
//!   `AsyncRead` with an idle timeout, so memory stays bounded (RNF-02).
//! - Nothing here logs a header: the `Authorization` of a request is a credential.

use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex, Once, PoisonError};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use futures_util::StreamExt as _;
use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Empty, Full, Limited, StreamBody};
use hyper::body::{Body as _, Frame, Incoming};
use hyper::client::conn::http1::SendRequest;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncReadExt as _, ReadBuf};
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;

use crate::common::{EngineError, Result};

/// The body of a request.
pub type Body = UnsyncBoxBody<Bytes, io::Error>;

/// How long a connection may take to be established (TCP + TLS).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
/// A response head must arrive within this (small requests).
pub const HEAD_TIMEOUT: Duration = Duration::from_secs(60);
/// Silence allowed while a body is downloaded.
pub const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
/// An idle connection older than this is not reused.
const MAX_IDLE: Duration = Duration::from_secs(15);
/// Idle connections kept per origin.
const MAX_IDLE_PER_ORIGIN: usize = 4;
/// Chunk of a streamed upload.
const CHUNK: usize = 64 * 1024;

/// Scheme, host and port of a server.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Origin {
    pub tls: bool,
    /// A name, an IPv4 address or a bracketed IPv6 address (`[::1]`).
    pub host: String,
    pub port: u16,
}

impl Origin {
    /// The `Host` header (the port only when it is not the default one).
    #[must_use]
    pub fn host_header(&self) -> String {
        let default = if self.tls { 443 } else { 80 };
        if self.port == default {
            self.host.clone()
        } else {
            format!("{}:{}", self.host, self.port)
        }
    }

    fn bare_host(&self) -> &str {
        self.host
            .strip_prefix('[')
            .and_then(|h| h.strip_suffix(']'))
            .unwrap_or(&self.host)
    }
}

/// A body from memory.
#[must_use]
pub fn bytes_body(bytes: Bytes) -> Body {
    Full::new(bytes)
        .map_err(|never| match never {})
        .boxed_unsync()
}

/// A body from memory cut into chunks of [`crate::pace::PACE_CHUNK`], each sent once `pace`
/// lets it go (a limited upload, SDD §10.17).
#[must_use]
pub fn paced_bytes_body(bytes: Bytes, pace: crate::pace::Pace) -> Body {
    let stream = futures_util::stream::unfold((bytes, pace), |(mut rest, pace)| async move {
        if rest.is_empty() {
            return None;
        }
        let chunk = rest.split_to(rest.len().min(crate::pace::PACE_CHUNK));
        pace(chunk.len() as u64).await;
        Some((Ok::<_, io::Error>(Frame::data(chunk)), (rest, pace)))
    });
    BodyExt::boxed_unsync(StreamBody::new(stream.boxed()))
}

/// No body.
#[must_use]
pub fn empty_body() -> Body {
    Empty::<Bytes>::new()
        .map_err(|never| match never {})
        .boxed_unsync()
}

/// The bytes of `file` streamed in chunks; `sent` is called with the bytes sent so far.
#[must_use]
pub fn file_body(
    file: tokio::fs::File,
    sent: Arc<dyn Fn(u64) + Send + Sync>,
    pace: Option<crate::pace::Pace>,
) -> Body {
    let stream = futures_util::stream::unfold((file, 0u64), move |(mut file, total)| {
        let sent = sent.clone();
        let pace = pace.clone();
        async move {
            let mut buf = vec![0u8; CHUNK];
            match file.read(&mut buf).await {
                Ok(0) => None,
                Ok(n) => {
                    buf.truncate(n);
                    if let Some(pace) = &pace {
                        pace(n as u64).await;
                    }
                    let total = total + n as u64;
                    sent(total);
                    Some((Ok(Frame::data(Bytes::from(buf))), (file, total)))
                }
                Err(e) => Some((Err(e), (file, total))),
            }
        }
    });
    BodyExt::boxed_unsync(StreamBody::new(stream.boxed()))
}

/// A request: method, path with its (already encoded) query, headers and body.
pub struct Request {
    pub method: &'static str,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Body,
    /// Deadline of the response head (uploads need longer: the body goes first).
    pub timeout: Duration,
}

impl std::fmt::Debug for Request {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never the headers: one of them is the signature.
        f.debug_struct("Request")
            .field("method", &self.method)
            .finish_non_exhaustive()
    }
}

struct Idle {
    since: Instant,
    sender: SendRequest<Body>,
}

struct Inner {
    tls: Arc<rustls::ClientConfig>,
    idle: Mutex<HashMap<Origin, Vec<Idle>>>,
}

/// See the module docs. Cheap to clone (shared pool).
#[derive(Clone)]
pub struct HttpClient {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for HttpClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpClient").finish_non_exhaustive()
    }
}

impl Default for HttpClient {
    fn default() -> Self {
        Self::new()
    }
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let mut config = rustls::ClientConfig::builder()
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    Arc::new(config)
}

/// A `hyper` error as the engines classify it.
fn hyper_error(e: &hyper::Error, context: &str) -> EngineError {
    if e.is_timeout() {
        return EngineError::Timeout(format!("{context}: {e}"));
    }
    if let Some(io) = std::error::Error::source(e).and_then(|s| s.downcast_ref::<io::Error>()) {
        return EngineError::from_io(io, context);
    }
    EngineError::Network(format!("{context}: {e}"))
}

fn connect_error(e: &io::Error, context: &str) -> EngineError {
    if let Some(tls) = e.get_ref().and_then(|r| r.downcast_ref::<rustls::Error>()) {
        return EngineError::Tls(format!("{context}: {tls}"));
    }
    EngineError::from_io(e, context)
}

impl HttpClient {
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Inner {
                tls: tls_config(),
                idle: Mutex::new(HashMap::new()),
            }),
        }
    }

    fn take_idle(&self, origin: &Origin) -> Option<SendRequest<Body>> {
        let mut idle = self
            .inner
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let list = idle.get_mut(origin)?;
        while let Some(entry) = list.pop() {
            if entry.since.elapsed() < MAX_IDLE
                && entry.sender.is_ready()
                && !entry.sender.is_closed()
            {
                return Some(entry.sender);
            }
        }
        None
    }

    fn give_back(&self, origin: Origin, sender: SendRequest<Body>) {
        if !sender.is_ready() || sender.is_closed() {
            return;
        }
        let mut idle = self
            .inner
            .idle
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let list = idle.entry(origin).or_default();
        list.retain(|e| e.since.elapsed() < MAX_IDLE);
        if list.len() < MAX_IDLE_PER_ORIGIN {
            list.push(Idle {
                since: Instant::now(),
                sender,
            });
        }
    }

    async fn connect(&self, origin: &Origin) -> Result<SendRequest<Body>> {
        let context = format!("{}:{}", origin.host, origin.port);
        let tcp = tokio::time::timeout(
            CONNECT_TIMEOUT,
            TcpStream::connect((origin.bare_host(), origin.port)),
        )
        .await
        .map_err(|_| EngineError::Timeout(format!("{context}: connection timed out")))?
        .map_err(|e| EngineError::from_io(&e, &context))?;
        let _ = tcp.set_nodelay(true);
        if origin.tls {
            let name = rustls::pki_types::ServerName::try_from(origin.bare_host().to_owned())
                .map_err(|e| EngineError::InvalidInput(format!("{context}: {e}")))?;
            let connector = tokio_rustls::TlsConnector::from(self.inner.tls.clone());
            let stream = tokio::time::timeout(CONNECT_TIMEOUT, connector.connect(name, tcp))
                .await
                .map_err(|_| EngineError::Timeout(format!("{context}: TLS handshake timed out")))?
                .map_err(|e| connect_error(&e, &context))?;
            Self::handshake(stream, &context).await
        } else {
            Self::handshake(tcp, &context).await
        }
    }

    async fn handshake<S>(stream: S, context: &str) -> Result<SendRequest<Body>>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| hyper_error(&e, context))?;
        tokio::spawn(async move {
            if let Err(e) = conn.await {
                tracing::debug!(error = %e, "cloud: http connection ended");
            }
        });
        Ok(sender)
    }

    /// Sends `request` to `origin`. Any status is returned: the caller decides what an error
    /// is. Cancelled → [`EngineError::Cancelled`].
    pub async fn send(
        &self,
        origin: &Origin,
        request: Request,
        cancel: &CancellationToken,
    ) -> Result<Response> {
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        let mut sender = match self.take_idle(origin) {
            Some(sender) => sender,
            None => {
                tokio::select! {
                    s = self.connect(origin) => s?,
                    () = cancel.cancelled() => return Err(EngineError::Cancelled),
                }
            }
        };
        let mut builder = hyper::Request::builder()
            .method(request.method)
            .uri(&request.path)
            .header(hyper::header::HOST, origin.host_header());
        for (name, value) in &request.headers {
            builder = builder.header(name.as_str(), value.as_str());
        }
        let http_request = builder
            .body(request.body)
            .map_err(|e| EngineError::InvalidInput(format!("request: {e}")))?;
        let context = format!("{} {}", request.method, origin.host);
        let response = tokio::select! {
            r = tokio::time::timeout(request.timeout, sender.send_request(http_request)) => match r {
                Err(_) => return Err(EngineError::Timeout(format!("{context}: no answer"))),
                Ok(Err(e)) => return Err(hyper_error(&e, &context)),
                Ok(Ok(response)) => response,
            },
            () = cancel.cancelled() => return Err(EngineError::Cancelled),
        };
        let (parts, body) = response.into_parts();
        Ok(Response {
            status: parts.status.as_u16(),
            headers: parts.headers,
            body,
            back: Some((self.clone(), origin.clone(), sender)),
        })
    }
}

/// A response: status, headers and the body still to read.
pub struct Response {
    pub status: u16,
    pub headers: hyper::HeaderMap,
    body: Incoming,
    back: Option<(HttpClient, Origin, SendRequest<Body>)>,
}

impl std::fmt::Debug for Response {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Response")
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Response {
    /// A header as text.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// The whole body (at most `limit` bytes). The connection goes back to the pool.
    pub async fn bytes(self, limit: usize) -> Result<Bytes> {
        let Self { body, back, .. } = self;
        let collected = tokio::time::timeout(IDLE_TIMEOUT, Limited::new(body, limit).collect())
            .await
            .map_err(|_| EngineError::Timeout("response body".into()))?
            .map_err(|e| EngineError::Network(format!("response body: {e}")))?
            .to_bytes();
        if let Some((client, origin, sender)) = back {
            client.give_back(origin, sender);
        }
        Ok(collected)
    }

    /// Reads and drops the body (a small error or an empty answer), so the connection can be
    /// reused.
    pub async fn discard(self) {
        let _ = self.bytes(64 * 1024).await;
    }

    /// The body as a stream of bytes (downloads). The connection is not reused.
    #[must_use]
    pub fn into_reader(self) -> BodyReader {
        BodyReader {
            body: self.body,
            pending: Bytes::new(),
            idle: Box::pin(tokio::time::sleep(IDLE_TIMEOUT)),
            done: false,
        }
    }
}

/// A downloaded body as an `AsyncRead`, with an idle timeout.
pub struct BodyReader {
    body: Incoming,
    pending: Bytes,
    idle: Pin<Box<tokio::time::Sleep>>,
    done: bool,
}

impl std::fmt::Debug for BodyReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BodyReader").finish_non_exhaustive()
    }
}

impl AsyncRead for BodyReader {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        loop {
            if !self.pending.is_empty() {
                let n = self.pending.len().min(buf.remaining());
                let chunk = self.pending.split_to(n);
                buf.put_slice(&chunk);
                return Poll::Ready(Ok(()));
            }
            if self.done {
                return Poll::Ready(Ok(()));
            }
            match Pin::new(&mut self.body).poll_frame(cx) {
                Poll::Ready(None) => {
                    self.done = true;
                }
                Poll::Ready(Some(Ok(frame))) => {
                    let deadline = tokio::time::Instant::now() + IDLE_TIMEOUT;
                    self.idle.as_mut().reset(deadline);
                    if let Ok(data) = frame.into_data() {
                        self.pending = data;
                    }
                }
                Poll::Ready(Some(Err(e))) => {
                    return Poll::Ready(Err(io::Error::new(io::ErrorKind::ConnectionReset, e)));
                }
                Poll::Pending => {
                    if self.idle.as_mut().poll(cx).is_ready() {
                        return Poll::Ready(Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            "download stalled",
                        )));
                    }
                    return Poll::Pending;
                }
            }
        }
    }
}

impl BodyReader {
    /// `true` once the body ended.
    #[must_use]
    pub fn is_end(&self) -> bool {
        self.done && self.pending.is_empty() && self.body.is_end_stream()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_header_omits_default_ports() {
        let o = |tls, host: &str, port| Origin {
            tls,
            host: host.into(),
            port,
        };
        assert_eq!(
            o(true, "s3.amazonaws.com", 443).host_header(),
            "s3.amazonaws.com"
        );
        assert_eq!(o(false, "127.0.0.1", 9000).host_header(), "127.0.0.1:9000");
        assert_eq!(o(false, "[::1]", 80).host_header(), "[::1]");
        assert_eq!(o(false, "[::1]", 80).bare_host(), "::1");
    }
}
