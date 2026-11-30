//! Port of the general bandwidth limit (`settings`, key `bandwidth`, SDD §10.17).

use arka_domain::shared::BandwidthPolicy;
use async_trait::async_trait;

use crate::ports::RepoError;

/// Where the general limit is kept.
#[async_trait]
pub trait BandwidthSettingsStore: Send + Sync {
    /// The general limit (`None` = none).
    async fn general(&self) -> Result<Option<BandwidthPolicy>, RepoError>;
    /// Replaces it (`None`: removes it).
    async fn set_general(&self, policy: Option<BandwidthPolicy>) -> Result<(), RepoError>;
}

/// In-memory [`BandwidthSettingsStore`] (tests and headless runs).
#[derive(Debug, Default)]
pub struct MemoryBandwidthSettings {
    policy: std::sync::Mutex<Option<BandwidthPolicy>>,
}

impl MemoryBandwidthSettings {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<BandwidthPolicy>> {
        self.policy
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

#[async_trait]
impl BandwidthSettingsStore for MemoryBandwidthSettings {
    async fn general(&self) -> Result<Option<BandwidthPolicy>, RepoError> {
        Ok(self.lock().clone())
    }

    async fn set_general(&self, policy: Option<BandwidthPolicy>) -> Result<(), RepoError> {
        *self.lock() = policy;
        Ok(())
    }
}
