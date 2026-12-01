//! Trust on first use in the integration tests: since #48 no connection sends a credential to
//! an SSH host key (or a TLS certificate) nobody confirmed, so a test learns the key the way
//! "Probar acceso" does: a first test that stops before logging in and only presents it.

use arka_application::ports::{AccessTestReport, AccessTester, ResolvedAccess};
use arka_domain::inventory::HostKeyFingerprint;

/// Learns the key `conn` (built without one) presents, checking that the test did **not** log
/// in, then trusts it and checks that the access now authenticates. Returns the key and the
/// authenticated report.
pub async fn trust_on_first_use<F>(
    tester: &dyn AccessTester,
    conn: F,
) -> (HostKeyFingerprint, AccessTestReport)
where
    F: Fn(Option<HostKeyFingerprint>) -> ResolvedAccess,
{
    let first = AccessTestReport::settle(tester.test(&conn(None)).await)
        .expect("the first test presents the key");
    assert!(
        !first.authenticated,
        "an unconfirmed key must not log in: {first:?}"
    );
    let key = first.host_key.expect("the server presents its key");
    let report = tester
        .test(&conn(Some(key.clone())))
        .await
        .expect("a trusted key logs in");
    assert!(report.authenticated, "{report:?}");
    (key, report)
}
