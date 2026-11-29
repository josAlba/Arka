//! HTTP/1.1 over the socket of the engine: one `direct-streamlocal` channel per request
//! (SSH) or one Unix connection (this Mac). Only called with allowlisted paths: `get` with
//! the read-only list (the monitor), `action` and `logs` with the actions list.

use bytes::Bytes;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::Request;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

use tokio_util::sync::CancellationToken;

use super::allowlist::ActionEndpoint;
#[cfg(any(unix, windows))]
use super::socket_denied;
use super::{Link, LogChunk, MAX_BODY, REQUEST_TIMEOUT, forwarding_refused, no_daemon};
use crate::common::{EngineError, Result};

async fn exchange<S>(stream: S, path: &str) -> Result<Vec<u8>>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    exchange_with(stream, "GET", path)
        .await
        .map(|(_, body)| body)
}

/// One request; returns the status (2xx or 304) and the body.
async fn exchange_with<S>(stream: S, method: &str, path: &str) -> Result<(u16, Vec<u8>)>
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| EngineError::Network(format!("docker: http handshake: {e}")))?;
    let driver = tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::debug!(error = %e, "docker: http connection ended");
        }
    });
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header(hyper::header::HOST, "docker")
        .header(hyper::header::ACCEPT, "application/json")
        .body(Empty::<Bytes>::new())
        .map_err(|e| EngineError::Internal(format!("docker: request: {e}")))?;
    let result = async {
        let response = sender
            .send_request(request)
            .await
            .map_err(|e| EngineError::Network(format!("docker: {e}")))?;
        let status = response.status();
        let body = Limited::new(response.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|e| EngineError::Protocol(format!("docker: body: {e}")))?
            .to_bytes()
            .to_vec();
        if status.is_success() || status.as_u16() == 304 {
            return Ok((status.as_u16(), body));
        }
        let message = serde_json::from_slice::<serde_json::Value>(&body)
            .ok()
            .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned))
            .unwrap_or_else(|| String::from_utf8_lossy(&body).chars().take(300).collect());
        Err(match status.as_u16() {
            404 => EngineError::NotFound(format!("docker: {message}")),
            401 | 403 => EngineError::PermissionDenied(format!("docker: {message}")),
            _ => EngineError::Protocol(format!("docker: HTTP {status}: {message}")),
        })
    }
    .await;
    driver.abort();
    result
}

/// Any connection to the engine.
pub(crate) trait Io: AsyncRead + AsyncWrite + Unpin + Send + 'static {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Io for T {}

/// The standard socket of the engine (`SocketPath::DEFAULT`).
#[cfg(windows)]
const STANDARD_SOCKET: &str = "/var/run/docker.sock";

/// Opens a connection to the socket of the engine.
async fn connect(link: &Link, socket: &str) -> Result<Box<dyn Io>> {
    match link {
        Link::Ssh(handle) => {
            let channel = handle
                .channel_open_direct_streamlocal(socket)
                .await
                .map_err(|e| match e {
                    russh::Error::ChannelOpenFailure(
                        russh::ChannelOpenFailure::AdministrativelyProhibited,
                    ) => forwarding_refused(),
                    russh::Error::ChannelOpenFailure(_) => no_daemon(socket),
                    other => crate::ssh_tunnel::map_ssh_err(other),
                })?;
            Ok(Box::new(channel.into_stream()))
        }
        Link::Local => {
            #[cfg(unix)]
            {
                let stream = tokio::net::UnixStream::connect(socket)
                    .await
                    .map_err(|e| match e.kind() {
                        std::io::ErrorKind::PermissionDenied => socket_denied(socket),
                        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused => {
                            no_daemon(socket)
                        }
                        _ => EngineError::from_io(&e, socket),
                    })?;
                Ok(Box::new(stream))
            }
            #[cfg(windows)]
            {
                // Docker Desktop answers on a named pipe, which the standard socket path
                // stands for. Any other path is a Unix socket, which cannot exist here: the
                // engine does not answer on it.
                const PIPE: &str = r"\\.\pipe\docker_engine";
                const ERROR_PIPE_BUSY: i32 = 231;
                if socket != STANDARD_SOCKET {
                    return Err(no_daemon(socket));
                }
                let pipe = tokio::net::windows::named_pipe::ClientOptions::new()
                    .open(PIPE)
                    .map_err(|e| match e.kind() {
                        std::io::ErrorKind::PermissionDenied => socket_denied(PIPE),
                        std::io::ErrorKind::NotFound => no_daemon(PIPE),
                        _ if e.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                            EngineError::Network(format!("docker: {PIPE} is busy"))
                        }
                        _ => EngineError::from_io(&e, PIPE),
                    })?;
                Ok(Box::new(pipe))
            }
            #[cfg(not(any(unix, windows)))]
            {
                let _ = socket;
                Err(EngineError::InvalidInput(
                    "docker: the local engine is not supported on this system".to_owned(),
                ))
            }
        }
    }
}

/// Time of an action (a stop waits up to 10 s for the container, plus the engine).
pub(crate) const ACTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// An action of the user (`POST`), already checked against the actions list by the caller.
/// Returns the status: 204 done, 304 nothing to do.
pub(crate) async fn action(link: &Link, socket: &str, endpoint: &ActionEndpoint) -> Result<u16> {
    debug_assert!(super::check_action_request(endpoint.method(), &endpoint.path()).is_ok());
    let path = endpoint.path();
    tokio::time::timeout(ACTION_TIMEOUT, async {
        let stream = connect(link, socket).await?;
        exchange_with(stream, endpoint.method(), &path).await
    })
    .await
    .map_err(|_| EngineError::Timeout(format!("docker: {} {path}", endpoint.method())))?
    .map(|(status, _)| status)
}

/// Streams `GET /containers/{id}/logs` (checked by the caller) to `sink` until the body
/// ends, `cancel` fires or the receiver goes away. Nothing is kept.
pub(crate) async fn logs(
    link: &Link,
    socket: &str,
    endpoint: &ActionEndpoint,
    sink: &tokio::sync::mpsc::Sender<LogChunk>,
    cancel: &CancellationToken,
) -> Result<()> {
    debug_assert!(super::check_action_request(endpoint.method(), &endpoint.path()).is_ok());
    let path = endpoint.path();
    let stream = tokio::time::timeout(REQUEST_TIMEOUT, connect(link, socket))
        .await
        .map_err(|_| EngineError::Timeout(format!("docker: GET {path}")))??;
    let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
        .await
        .map_err(|e| EngineError::Network(format!("docker: http handshake: {e}")))?;
    let driver = tokio::spawn(async move {
        if let Err(e) = conn.await {
            tracing::debug!(error = %e, "docker: logs connection ended");
        }
    });
    let request = Request::get(&path)
        .header(hyper::header::HOST, "docker")
        .body(Empty::<Bytes>::new())
        .map_err(|e| EngineError::Internal(format!("docker: request: {e}")))?;
    let result = async {
        let response = tokio::select! {
            () = cancel.cancelled() => return Ok(()),
            r = tokio::time::timeout(REQUEST_TIMEOUT, sender.send_request(request)) => r
                .map_err(|_| EngineError::Timeout(format!("docker: GET {path}")))?
                .map_err(|e| EngineError::Network(format!("docker: {e}")))?,
        };
        let status = response.status();
        let multiplexed = response
            .headers()
            .get(hyper::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.contains("multiplexed"));
        let mut body = response.into_body();
        if !status.is_success() {
            let bytes = Limited::new(body, 64 * 1024)
                .collect()
                .await
                .map(|b| b.to_bytes().to_vec())
                .unwrap_or_default();
            let message = serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|v| v.get("message").and_then(|m| m.as_str()).map(str::to_owned))
                .unwrap_or_else(|| String::from_utf8_lossy(&bytes).chars().take(300).collect());
            return Err(match status.as_u16() {
                404 => EngineError::NotFound(format!("docker: {message}")),
                _ => EngineError::Protocol(format!("docker: HTTP {status}: {message}")),
            });
        }
        let mut demux = LogDemuxer::new(multiplexed);
        loop {
            let frame = tokio::select! {
                () = cancel.cancelled() => return Ok(()),
                f = body.frame() => f,
            };
            let Some(frame) = frame else { return Ok(()) };
            let frame = frame.map_err(|e| EngineError::Network(format!("docker: logs: {e}")))?;
            if let Ok(data) = frame.into_data() {
                for chunk in demux.push(&data) {
                    if sink.send(chunk).await.is_err() {
                        return Ok(());
                    }
                }
            }
        }
    }
    .await;
    driver.abort();
    result
}

/// Splits the log stream of the engine into stdout and stderr chunks. Without a TTY the
/// engine multiplexes both (8-byte headers: stream, 0, 0, 0, size big-endian); with a TTY
/// the bytes come raw. The content type says which; old engines omit it, then the first
/// header decides.
pub(crate) struct LogDemuxer {
    multiplexed: Option<bool>,
    pending: Vec<u8>,
}

impl LogDemuxer {
    pub(crate) const fn new(multiplexed: Option<bool>) -> Self {
        Self {
            multiplexed,
            pending: Vec::new(),
        }
    }

    pub(crate) fn push(&mut self, data: &[u8]) -> Vec<LogChunk> {
        self.pending.extend_from_slice(data);
        if self.multiplexed.is_none() {
            if self.pending.len() < 8 {
                return Vec::new();
            }
            let h = &self.pending[..8];
            self.multiplexed = Some(h[0] <= 2 && h[1] == 0 && h[2] == 0 && h[3] == 0);
        }
        let mut out = Vec::new();
        if self.multiplexed == Some(false) {
            out.push(LogChunk {
                stderr: false,
                data: std::mem::take(&mut self.pending),
            });
            return out;
        }
        loop {
            if self.pending.len() < 8 {
                break;
            }
            let size = u32::from_be_bytes([
                self.pending[4],
                self.pending[5],
                self.pending[6],
                self.pending[7],
            ]) as usize;
            if self.pending.len() < 8 + size {
                break;
            }
            let stderr = self.pending[0] == 2;
            let data = self.pending[8..8 + size].to_vec();
            self.pending.drain(..8 + size);
            if !data.is_empty() {
                out.push(LogChunk { stderr, data });
            }
        }
        out
    }
}

async fn get_once(link: &Link, socket: &str, path: &str) -> Result<Vec<u8>> {
    // OpenSSH answers "connect failed" both for a missing socket and for one the user may
    // not open: the CLI fallback tells them apart.
    exchange(connect(link, socket).await?, path).await
}

/// `GET path` (already checked against the allowlist by the caller).
pub(crate) async fn get(link: &Link, socket: &str, path: &str) -> Result<Vec<u8>> {
    debug_assert!(super::check_request("GET", path).is_ok());
    tokio::time::timeout(REQUEST_TIMEOUT, get_once(link, socket, path))
        .await
        .map_err(|_| EngineError::Timeout(format!("docker: GET {path}")))?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(stream: u8, text: &str) -> Vec<u8> {
        let mut out = vec![stream, 0, 0, 0];
        out.extend_from_slice(&u32::try_from(text.len()).unwrap().to_be_bytes());
        out.extend_from_slice(text.as_bytes());
        out
    }

    #[test]
    fn the_multiplexed_stream_is_split_across_chunks() {
        let mut bytes = frame(1, "ready\n");
        bytes.extend(frame(2, "warning: x\n"));
        let mut demux = LogDemuxer::new(None);
        let mut chunks = demux.push(&bytes[..5]);
        chunks.extend(demux.push(&bytes[5..17]));
        chunks.extend(demux.push(&bytes[17..]));
        assert_eq!(
            chunks,
            vec![
                LogChunk {
                    stderr: false,
                    data: b"ready\n".to_vec()
                },
                LogChunk {
                    stderr: true,
                    data: b"warning: x\n".to_vec()
                },
            ]
        );
    }

    #[test]
    fn a_tty_stream_comes_raw() {
        let mut demux = LogDemuxer::new(Some(false));
        assert_eq!(
            demux.push(b"hello"),
            vec![LogChunk {
                stderr: false,
                data: b"hello".to_vec()
            }]
        );
        let mut guess = LogDemuxer::new(None);
        assert!(guess.push(b"2026-1").is_empty());
        assert_eq!(
            guess.push(b"1-27 boot\n")[0].data,
            b"2026-11-27 boot\n".to_vec()
        );
    }
}
