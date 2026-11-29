//! Adapters of the operations context (SDD §10.8): the verification of the stored versions and
//! its background service (RF-22), the scan of the repository (RF-25) and the webhook (RF-21).
//! The configuration XML and its cipher are in [`crate::config_xml`].

mod scanner;
mod verification;
mod verifier;
mod webhook;

pub(crate) use scanner::{
    SEALED_WITHOUT_CATALOG, describe, hash_file, is_version_file, parse_sha256_sidecar,
};
pub use scanner::{VolumeScanner, scan_root};
pub use verification::{
    LocalTime, MemoryVerificationLog, PassSummary, VerificationDeps, VerificationLog,
    VerificationService, VerificationTiming, VerifyDispatcher,
};
pub use verifier::VolumeVerifier;
pub use webhook::{HttpWebhookClient, body as webhook_body};

#[cfg(test)]
mod tests;
