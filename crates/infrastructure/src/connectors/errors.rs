//! Translation of engine errors and progress into the application's port types.

use arka_application::ports::{ConnectorError, ConnectorErrorKind, Transfer, TransferContext};
use arka_engines::{EngineError, Progress, ProgressSink};

/// Maps an [`EngineError`] to a [`ConnectorError`], keeping the transient / permanent
/// classification (network, timeout and lock stay transient).
#[must_use]
pub fn map_engine_error(error: EngineError) -> ConnectorError {
    use ConnectorErrorKind as K;
    let (kind, message) = match error {
        EngineError::Cancelled => return ConnectorError::cancelled(),
        EngineError::Network(m) => (K::Network, m),
        EngineError::Timeout(m) => (K::Timeout, m),
        EngineError::Lock(m) => (K::Lock, m),
        EngineError::Auth(m) => (K::Auth, m),
        EngineError::PermissionDenied(m) => (K::PermissionDenied, m),
        EngineError::NotFound(m) => (K::NotFound, m),
        EngineError::DiskFull(m) => (K::DiskFull, m),
        EngineError::HostKeyMismatch { expected, actual } => (
            K::HostKeyMismatch,
            format!("expected {expected}, presented {actual}"),
        ),
        EngineError::UntrustedCertificate { fingerprint } => {
            let message = format!("the TLS certificate {fingerprint} was never confirmed");
            return unconfirmed(&fingerprint, message);
        }
        EngineError::HostKeyUnconfirmed { fingerprint } => {
            let message = format!("the SSH host key {fingerprint} was never confirmed");
            return unconfirmed(&fingerprint, message);
        }
        EngineError::Tls(m) => (K::Tls, m),
        EngineError::Protocol(m) => (K::Protocol, m),
        EngineError::InvalidInput(m) => (K::InvalidInput, m),
        EngineError::AlreadyExists(m) => (K::Conflict, m),
        EngineError::CorruptArchive(m) | EngineError::Io(m) | EngineError::Internal(m) => {
            (K::Internal, m)
        }
    };
    ConnectorError::new(kind, message)
}

/// A key nobody confirmed: `HostKeyUnknown`, carrying it for the access test (TOFU).
fn unconfirmed(fingerprint: &str, message: String) -> ConnectorError {
    match arka_domain::inventory::HostKeyFingerprint::new(fingerprint) {
        Ok(key) => ConnectorError::unconfirmed_key(key, message),
        Err(_) => ConnectorError::new(ConnectorErrorKind::HostKeyUnknown, message),
    }
}

/// Classifies a local or remote I/O error (`context` = path or operation).
#[must_use]
pub fn map_io_error(error: &std::io::Error, context: &str) -> ConnectorError {
    map_engine_error(EngineError::from_io(error, context))
}

/// Engine progress sink that forwards to a [`TransferContext`].
pub(crate) struct TransferSink<'a>(pub &'a TransferContext);

impl ProgressSink for TransferSink<'_> {
    fn report(&self, p: Progress) {
        self.0.report(to_transfer(p));
    }
}

/// `Progress` (engine) → `Transfer` (port).
#[must_use]
pub fn to_transfer(p: Progress) -> Transfer {
    Transfer {
        bytes: p.bytes_done,
        items: p.items_done,
        current_item: p.current_item,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use tokio_util::sync::CancellationToken;

    use super::*;

    #[test]
    fn keeps_transient_and_permanent_classification() {
        let cases = [
            (EngineError::Network("x".into()), K::Network, true),
            (EngineError::Timeout("x".into()), K::Timeout, true),
            (EngineError::Lock("x".into()), K::Lock, true),
            (EngineError::Auth("x".into()), K::Auth, false),
            (
                EngineError::PermissionDenied("x".into()),
                K::PermissionDenied,
                false,
            ),
            (EngineError::NotFound("x".into()), K::NotFound, false),
            (EngineError::DiskFull("x".into()), K::DiskFull, false),
            (
                EngineError::HostKeyMismatch {
                    expected: "a".into(),
                    actual: "b".into(),
                },
                K::HostKeyMismatch,
                false,
            ),
            (EngineError::Tls("x".into()), K::Tls, false),
            (EngineError::Protocol("x".into()), K::Protocol, false),
            (
                EngineError::InvalidInput("x".into()),
                K::InvalidInput,
                false,
            ),
            (EngineError::CorruptArchive("x".into()), K::Internal, false),
            (EngineError::Io("x".into()), K::Internal, false),
            (EngineError::Internal("x".into()), K::Internal, false),
            (EngineError::Cancelled, K::Cancelled, false),
        ];
        for (engine, kind, transient) in cases {
            assert_eq!(engine.is_transient(), transient, "{engine:?}");
            let mapped = map_engine_error(engine.clone());
            assert_eq!(mapped.kind, kind, "{engine:?}");
            assert_eq!(mapped.is_transient(), transient, "{engine:?}");
        }
    }

    use ConnectorErrorKind as K;

    #[test]
    fn host_key_mismatch_mentions_both_keys() {
        let e = map_engine_error(EngineError::HostKeyMismatch {
            expected: "SHA256:old".into(),
            actual: "SHA256:new".into(),
        });
        assert!(e.message.contains("SHA256:old") && e.message.contains("SHA256:new"));
    }

    #[test]
    fn io_errors_are_classified() {
        let gone = map_io_error(&std::io::Error::from(std::io::ErrorKind::NotFound), "/a");
        assert!(gone.is_not_found());
        let reset = map_io_error(
            &std::io::Error::from(std::io::ErrorKind::ConnectionReset),
            "",
        );
        assert!(reset.is_transient());
        // ENOSPC on Unix, ERROR_DISK_FULL on Windows.
        let code = if cfg!(windows) { 112 } else { 28 };
        let full = map_io_error(&std::io::Error::from_raw_os_error(code), "");
        assert_eq!(full.kind, K::DiskFull);
    }

    #[test]
    fn progress_is_forwarded_as_transfer() {
        let seen = Arc::new(Mutex::new(None));
        let sink_seen = seen.clone();
        let ctx = TransferContext::new(CancellationToken::new(), move |t| {
            *sink_seen.lock().unwrap() = Some(t);
        });
        TransferSink(&ctx).report(Progress {
            bytes_done: 10,
            bytes_total: Some(20),
            items_done: 2,
            items_total: Some(3),
            current_item: Some("orders".into()),
        });
        assert_eq!(
            seen.lock().unwrap().clone(),
            Some(Transfer {
                bytes: 10,
                items: 2,
                current_item: Some("orders".into())
            })
        );
    }
}
