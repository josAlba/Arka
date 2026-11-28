//! Certificate check of FTPS: a public CA, or a certificate pinned on first use (TOFU).

use std::sync::{Arc, Mutex, Once};

use base64::Engine as _;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use suppaftp::tokio::AsyncRustlsConnector;

use super::CertInfo;
use crate::common::{EngineError, Result};
use crate::sftp::fingerprints_match;

fn ensure_crypto_provider() {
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

#[derive(Debug)]
struct PinningVerifier {
    webpki: Arc<WebPkiServerVerifier>,
    expected: Option<String>,
    accept_unknown: bool,
    seen: Arc<Mutex<Option<CertInfo>>>,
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
        if let Ok(mut seen) = self.seen.lock() {
            // Data connections present the same certificate: keep the first one.
            if seen.is_none() {
                *seen = Some(CertInfo {
                    fingerprint: fingerprint.clone(),
                    ca_valid,
                });
            }
        }
        if ca_valid || pinned || (self.expected.is_none() && self.accept_unknown) {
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

/// A rustls connector for the control and data connections of one session. The same
/// configuration (and its session cache) serves both, so servers that require TLS session
/// reuse on the data connection accept it.
pub(super) fn connector(
    expected: Option<String>,
    accept_unknown: bool,
    seen: Arc<Mutex<Option<CertInfo>>>,
) -> Result<AsyncRustlsConnector> {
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
            accept_unknown,
            seen,
        }))
        .with_no_client_auth();
    Ok(AsyncRustlsConnector::from(
        tokio_rustls::TlsConnector::from(Arc::new(config)),
    ))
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
}
