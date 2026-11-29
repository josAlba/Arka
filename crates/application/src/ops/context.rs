//! The ports of the operations handlers, assembled by the composition root.

use std::sync::Arc;

use crate::bus::TransactionScope;

use super::alerts::ports::{AlertReader, AlertRepository};
use super::ports::{
    ActivityRecorder, ConfigCipher, ConfigCodec, RepositoryScanner, VerificationRunner,
    VersionCatalog, VersionVerifier, WebhookClient,
};
use crate::daily::ports::DailyStore;
use crate::storage::ports::DestinationRepository;

/// What the operations commands and queries need besides the [`crate::AppContext`].
#[derive(Clone)]
pub struct OpsContext {
    /// Re-hashes stored versions.
    pub verifier: Arc<dyn VersionVerifier>,
    /// The periodic verification in the background.
    pub verification: Arc<dyn VerificationRunner>,
    /// Walks the repository (`RebuildCatalog`).
    pub scanner: Arc<dyn RepositoryScanner>,
    /// Every version of the registry.
    pub catalog: Arc<dyn VersionCatalog>,
    /// The XML of the configuration.
    pub codec: Arc<dyn ConfigCodec>,
    /// Seals the secrets of an exported configuration.
    pub cipher: Arc<dyn ConfigCipher>,
    pub webhook: Arc<dyn WebhookClient>,
    /// Summary entries of the activity log (import, rebuild).
    pub activity: Arc<dyn ActivityRecorder>,
    /// One write transaction for the changes of an import or a rebuild, opened only after
    /// the slow part (scanning, hashing, scrypt) is done.
    pub scope: Arc<dyn TransactionScope>,
    /// The notification centre (`alerts`).
    pub alerts: Arc<dyn AlertRepository>,
    /// `rm_alerts`.
    pub alert_reader: Arc<dyn AlertReader>,
    /// The destinations, exported and imported with the configuration (SDD §9.5).
    pub destinations: Arc<dyn DestinationRepository>,
    /// The general run conditions (SDD §10.13), exported with the settings.
    pub daily: Arc<dyn DailyStore>,
}
