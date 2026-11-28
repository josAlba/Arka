//! Cloud destinations (SDD §11.4, RF-36, wave 3-cloud): S3-compatible object storage and
//! WebDAV over a small HTTP/1.1 client (`hyper` + `rustls`/`ring`, the stack the engines
//! already ship). ADR-011 named `opendal`; it was not used because it exposes neither
//! `ListMultipartUploads` (the cleanup of interrupted uploads) nor the WebDAV quota
//! (RFC 4331), and it would add ~200 crates and a second TLS stack (see the ADR).
//!
//! - **S3**: Signature Version 4, path-style or virtual-hosted addressing, multipart uploads
//!   that stay invisible until `CompleteMultipartUpload`, every request body signed with its
//!   SHA-256 (the service rejects a body that does not match).
//! - **WebDAV**: basic authentication, uploads to a hidden temporary name then `MOVE`
//!   (`Overwrite: F`), `PROPFIND` for listings and the quota.
//! - Transient failures (network, timeouts, `5xx`, `429`) are retried with backoff; the
//!   others are classified for the destinations (`401/403` credentials, `404` missing,
//!   `507` full).

pub mod encode;
pub mod http;
pub mod s3;
pub mod sigv4;
pub mod webdav;
pub mod xml;

use std::future::Future;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::common::{EngineError, Result};

/// Attempts of a request that fails with a transient error.
pub const ATTEMPTS: u32 = 4;
/// First delay between attempts (doubled each time, with jitter, up to 8 s).
const BASE_DELAY: Duration = Duration::from_millis(400);

/// A pseudo-random jitter of up to `max` (no RNG dependency: the clock's nanoseconds).
fn jitter(max: Duration) -> Duration {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.subsec_nanos());
    let max_ms = u64::try_from(max.as_millis()).unwrap_or(u64::MAX).max(1);
    Duration::from_millis(u64::from(nanos) % max_ms)
}

/// Runs `op` until it succeeds, fails with a permanent error or `ATTEMPTS` run out.
pub async fn retry<T, F, Fut>(cancel: &CancellationToken, mut op: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut attempt = 0;
    loop {
        match op().await {
            Ok(value) => return Ok(value),
            Err(e) if e.is_transient() && attempt + 1 < ATTEMPTS => {
                attempt += 1;
                let delay = BASE_DELAY
                    .saturating_mul(1 << attempt)
                    .min(Duration::from_secs(8));
                let delay = delay + jitter(delay / 2);
                tracing::debug!(attempt, error = %e, "cloud: retrying");
                tokio::select! {
                    () = tokio::time::sleep(delay) => {}
                    () = cancel.cancelled() => return Err(EngineError::Cancelled),
                }
            }
            Err(e) => return Err(e),
        }
    }
}

/// An HTTP status (and the error code of the body, when the service gives one) as the
/// engines classify it.
#[must_use]
pub fn status_error(service: &str, status: u16, code: Option<&str>, message: &str) -> EngineError {
    let code = code.unwrap_or_default();
    let text = if code.is_empty() {
        format!("{service}: HTTP {status}: {message}")
    } else {
        format!("{service}: HTTP {status} {code}: {message}")
    };
    match (status, code) {
        (_, "SlowDown" | "InternalError" | "ServiceUnavailable" | "RequestTimeout") => {
            EngineError::Network(text)
        }
        (
            _,
            "InvalidAccessKeyId"
            | "SignatureDoesNotMatch"
            | "InvalidToken"
            | "ExpiredToken"
            | "RequestTimeTooSkewed"
            | "AuthorizationHeaderMalformed",
        )
        | (401, _) => EngineError::Auth(text),
        (403, _) => EngineError::PermissionDenied(text),
        (404, _) => EngineError::NotFound(text),
        (409 | 412, _) => EngineError::AlreadyExists(text),
        (413, _) | (_, "EntityTooLarge") => EngineError::InvalidInput(format!("too large: {text}")),
        (507, _) | (_, "QuotaExceeded") => EngineError::DiskFull(text),
        (408 | 425 | 429 | 500 | 502 | 503 | 504, _) => EngineError::Network(text),
        _ => EngineError::Protocol(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_are_classified() {
        assert!(matches!(
            status_error("s3", 403, Some("InvalidAccessKeyId"), ""),
            EngineError::Auth(_)
        ));
        assert!(matches!(
            status_error("s3", 403, Some("AccessDenied"), ""),
            EngineError::PermissionDenied(_)
        ));
        assert!(matches!(
            status_error("s3", 404, Some("NoSuchBucket"), ""),
            EngineError::NotFound(_)
        ));
        assert!(status_error("s3", 503, Some("SlowDown"), "").is_transient());
        assert!(status_error("s3", 500, None, "").is_transient());
        assert!(status_error("dav", 429, None, "").is_transient());
        assert!(status_error("s3", 400, Some("RequestTimeout"), "").is_transient());
        assert!(matches!(
            status_error("dav", 507, None, ""),
            EngineError::DiskFull(_)
        ));
        assert!(matches!(
            status_error("dav", 412, None, ""),
            EngineError::AlreadyExists(_)
        ));
        assert!(matches!(
            status_error("s3", 400, Some("EntityTooLarge"), ""),
            EngineError::InvalidInput(_)
        ));
        assert!(matches!(
            status_error("s3", 400, Some("MalformedXML"), ""),
            EngineError::Protocol(_)
        ));
        assert!(!status_error("dav", 401, None, "").is_transient());
    }

    #[tokio::test(start_paused = true)]
    async fn retries_only_transient_errors() {
        let cancel = CancellationToken::new();
        let mut calls = 0;
        let r: Result<u8> = retry(&cancel, || {
            calls += 1;
            let n = calls;
            async move {
                if n < 3 {
                    Err(EngineError::Network("flaky".into()))
                } else {
                    Ok(7)
                }
            }
        })
        .await;
        assert_eq!(r.unwrap(), 7);
        assert_eq!(calls, 3);
        let mut calls = 0;
        let r: Result<u8> = retry(&cancel, || {
            calls += 1;
            async { Err(EngineError::Auth("no".into())) }
        })
        .await;
        assert!(matches!(r, Err(EngineError::Auth(_))));
        assert_eq!(calls, 1);
        let mut calls = 0;
        let r: Result<u8> = retry(&cancel, || {
            calls += 1;
            async { Err(EngineError::Timeout("slow".into())) }
        })
        .await;
        assert!(r.is_err());
        assert_eq!(calls, ATTEMPTS);
    }
}
