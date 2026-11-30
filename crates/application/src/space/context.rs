//! Everything the space handlers need, assembled by the composition root.

use std::sync::Arc;

use super::ports::{DataDirProbe, SpaceProbes, SpaceReader, SpaceWatchRepository};
use crate::ports::{
    Clock, DestinationStore, PlanRepository, SchematicReader, SecretStore, ServerRepository,
    ServerSlots, SettingsRepository, Sleeper,
};
use crate::source_control::ports::ExecCapabilityStore;

/// The destinations to measure (SDD §6.11): their aggregates and stores.
#[derive(Clone)]
pub struct SpaceDestinations {
    pub destinations: Arc<dyn crate::storage::ports::DestinationRepository>,
    pub stores: Arc<dyn crate::storage::ports::DestinationStores>,
    /// The copies of each destination: its maximum space (SDD §6.11.3).
    pub versions: Arc<dyn crate::ports::VersionRepository>,
    /// The deduplicated repositories: their shared space counts once (ADR-013 §5).
    pub repositories: Arc<dyn crate::storage::dedup::DedupRepositories>,
}

/// The ports of the space watch (SDD §10.9).
#[derive(Clone)]
pub struct SpaceContext {
    pub servers: Arc<dyn ServerRepository>,
    /// The file tasks of each server: their roots are measured.
    pub plans: Arc<dyn PlanRepository>,
    /// Names of the servers and the next copies (with the size of their last versions).
    pub schematic: Arc<dyn SchematicReader>,
    /// The global thresholds (`Settings.space`).
    pub settings: Arc<dyn SettingsRepository>,
    pub watches: Arc<dyn SpaceWatchRepository>,
    /// `rm_space`.
    pub reader: Arc<dyn SpaceReader>,
    pub probes: SpaceProbes,
    /// Where the databases keep their files.
    pub data_dirs: Vec<Arc<dyn DataDirProbe>>,
    /// Whether an SSH access may run `df` (`git_capabilities.can_exec`).
    pub capabilities: Arc<dyn ExecCapabilityStore>,
    pub secrets: Arc<dyn SecretStore>,
    /// *Este Mac*: the repository volume.
    pub destination: Arc<dyn DestinationStore>,
    /// A measure never competes with a backup of the same server.
    pub slots: Arc<dyn ServerSlots>,
    pub sleeper: Arc<dyn Sleeper>,
    pub clock: Arc<dyn Clock>,
    /// `None`: only *Este Mac* (tests).
    pub storage: Option<SpaceDestinations>,
}
