//! The bandwidth limit of a server (SDD §10.17).

use crate::shared::BandwidthPolicy;

/// The bandwidth limit of a server: its extraction (download) and its restores and uploads
/// of the file explorer (upload). Database dumps are only limited with
/// `apply_to_databases`, because limiting a dump makes its consistent transaction longer.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ServerBandwidth {
    policy: BandwidthPolicy,
    apply_to_databases: bool,
}

impl ServerBandwidth {
    #[must_use]
    pub const fn new(policy: BandwidthPolicy, apply_to_databases: bool) -> Self {
        Self {
            policy,
            apply_to_databases,
        }
    }

    #[must_use]
    pub const fn policy(&self) -> &BandwidthPolicy {
        &self.policy
    }

    #[must_use]
    pub const fn applies_to_databases(&self) -> bool {
        self.apply_to_databases
    }
}
