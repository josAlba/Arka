//! Everything the Storage handlers, the `Storing` phase and the copy synchronizer need.

use std::sync::Arc;

use super::dedup::DedupRepositories;
use super::ports::{
    CompactionTrigger, CopyEncryptor, DeliveryObserver, DestinationReader, DestinationRepository,
    DestinationStores, SyncTrigger, TransferRepository, TransferRuntime, VolumeWatcher,
};
use crate::context::FireCalendar;
use crate::ports::{
    Clock, DestinationStore, OutboxWriter, PlanRepository, SecretStore, ServerRepository,
    StagingArea, VersionRepository,
};
use crate::space::ports::SpaceReader;

/// The ports of the Storage context (SDD §6.11, §10.6).
#[derive(Clone)]
pub struct StorageContext {
    pub destinations: Arc<dyn DestinationRepository>,
    pub stores: Arc<dyn DestinationStores>,
    pub volumes: Arc<dyn VolumeWatcher>,
    pub reader: Arc<dyn DestinationReader>,
    /// The last measure of each destination (`rm_space`).
    pub space: Arc<dyn SpaceReader>,
    pub plans: Arc<dyn PlanRepository>,
    pub servers: Arc<dyn ServerRepository>,
    pub versions: Arc<dyn VersionRepository>,
    pub outbox: Arc<dyn OutboxWriter>,
    pub secrets: Arc<dyn SecretStore>,
    /// Where the synchronizer downloads a copy of a remote primary before delivering it.
    pub staging: Arc<dyn StagingArea>,
    /// The repository of *Este Mac* (its status and its files).
    pub this_mac: Arc<dyn DestinationStore>,
    /// Encrypts the copies of the destinations that ask for it (SDD §16.1).
    pub encryptor: Arc<dyn CopyEncryptor>,
    /// The identities unlocked in this session (reading encrypted copies).
    pub keys: Arc<super::crypto::DestinationKeys>,
    /// Speed and reliability of each destination (SDD §6.11.1).
    pub stats: Arc<dyn super::ports::DestinationStatsReader>,
    /// The quick measure of "Probar".
    pub probe: Arc<dyn super::ports::SpeedProbe>,
    pub sync: Arc<dyn SyncTrigger>,
    pub observer: Arc<dyn DeliveryObserver>,
    pub clock: Arc<dyn Clock>,
    /// Testers of the accesses: the SSH host key or TLS certificate a remote destination
    /// presents (TOFU, like the servers).
    pub connectors: Arc<crate::ports::ConnectorRegistry>,
    /// GFS buckets of the retention of each destination.
    pub calendar: Arc<dyn FireCalendar>,
    /// The transfers between destinations (SDD §6.11.2): their retention waits meanwhile.
    pub transfers: Arc<dyn TransferRepository>,
    /// Runs them in the background.
    pub transfer_runtime: Arc<dyn TransferRuntime>,
    /// The deduplicated repositories (ADR-013): the retention deletes their trees and the
    /// maximum space counts their shared space.
    pub repositories: Arc<dyn DedupRepositories>,
    /// Their compactions (SDD §10.16).
    pub compaction: Arc<dyn CompactionTrigger>,
}
