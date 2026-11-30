//! Certificate check of FTPS: a public CA, or a certificate pinned on first use (TOFU). The
//! check itself lives in [`crate::tls_pin`] (shared with the databases).

use suppaftp::tokio::AsyncRustlsConnector;

use crate::common::Result;
use crate::tls_pin::{SeenCert, client_config};

pub use crate::tls_pin::fingerprint_der;

/// A rustls connector for the control and data connections of one session. The same
/// configuration (and its session cache) serves both, so servers that require TLS session
/// reuse on the data connection accept it. Without `expected`, only a certificate valid for
/// a public CA passes: an unknown one fails the handshake, before `USER`/`PASS`.
pub(super) fn connector(expected: Option<String>, seen: SeenCert) -> Result<AsyncRustlsConnector> {
    let config = client_config(expected, seen)?;
    Ok(AsyncRustlsConnector::from(
        tokio_rustls::TlsConnector::from(config),
    ))
}
