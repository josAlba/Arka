//! HTTP/1.1 over the socket of the engine: one `direct-streamlocal` channel per request
//! (SSH) or one Unix connection (this Mac). Only called with allowlisted paths.

use bytes::Bytes;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::Request;
use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite};

use super::{Link, MAX_BODY, REQUEST_TIMEOUT, forwarding_refused, no_daemon, socket_denied};
use crate::common::{EngineError, Result};

async fn exchange<S>(stream: S, path: &str) -> Result<Vec<u8>>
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
    let request = Request::get(path)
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
        if status.is_success() {
            return Ok(body);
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

async fn get_once(link: &Link, socket: &str, path: &str) -> Result<Vec<u8>> {
    match link {
        Link::Ssh(handle) => {
            let channel = handle
                .channel_open_direct_streamlocal(socket)
                .await
                .map_err(|e| match e {
                    russh::Error::ChannelOpenFailure(
                        russh::ChannelOpenFailure::AdministrativelyProhibited,
                    ) => forwarding_refused(),
                    // OpenSSH answers "connect failed" both for a missing socket and for one
                    // the user may not open: the CLI fallback tells them apart.
                    russh::Error::ChannelOpenFailure(_) => no_daemon(socket),
                    other => crate::ssh_tunnel::map_ssh_err(other),
                })?;
            exchange(channel.into_stream(), path).await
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
                exchange(stream, path).await
            }
            #[cfg(not(unix))]
            {
                let _ = (socket, path);
                Err(EngineError::InvalidInput(
                    "docker: the local engine is only supported on macOS".to_owned(),
                ))
            }
        }
    }
}

/// `GET path` (already checked against the allowlist by the caller).
pub(crate) async fn get(link: &Link, socket: &str, path: &str) -> Result<Vec<u8>> {
    debug_assert!(super::check_request("GET", path).is_ok());
    tokio::time::timeout(REQUEST_TIMEOUT, get_once(link, socket, path))
        .await
        .map_err(|_| EngineError::Timeout(format!("docker: GET {path}")))?
}
