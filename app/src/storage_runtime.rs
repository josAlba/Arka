//! The Storage context at run time (ADR-011): the volumes of this computer, the store of each
//! destination, the copy synchronizer and the monitor of the destinations.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use arka_application::FireCalendar;
use arka_application::bus::CommandBus;
use arka_application::ops::ports::Notifier;
use arka_application::ports::{Clock, PowerGuard, SecretStore, StagingArea};
use arka_application::space::commands::CheckSpaceNow;
use arka_application::space::dto::SpaceSubjectRefDto;
use arka_application::storage::commands::{DestinationObservation, ObserveDestination};
use arka_application::storage::crypto::{DestinationKeys, Encryptor};
use arka_application::storage::dto::{DeliveryProgressDto, TransferProgressDto};
use arka_application::storage::ports::{
    DeliveryObserver, DestinationRepository, SealingCopies, VolumeWatcher,
};
use arka_application::storage::{
    CopySynchronizer, DeliveryProgressSink, DestinationTransferService, StorageContext,
    TransferProgressSink,
};
use arka_domain::ops::SpaceSubject;
use arka_domain::shared::{DestinationId, TransferId};
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_infrastructure::destinations::{
    CatalogReadStore, DestinationRegistry, FileSpeedProbe, SystemVolumeWatcher,
};
use arka_infrastructure::encryption::AgeEncryptor;
use arka_infrastructure::persistence::Persistence;
use arka_infrastructure::repository::VolumeDestination;
use arka_infrastructure::scheduling::{
    CompactionHandle, CompactionRuntime, DestinationLocks, DestinationMonitor,
    DestinationMonitorDeps, SyncHandle, SyncRuntime, TransferHandle, TransferRunner,
};
use arka_infrastructure::space::SqliteSpaceRepository;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::events::{UiEmitter, UiEvent};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// After a delivery: measure the destination (SDD §10.9), without blocking the delivery. The
/// bus is bound once it exists.
#[derive(Default)]
pub struct SpaceAfterDelivery {
    bus: OnceLock<Arc<CommandBus>>,
}

impl SpaceAfterDelivery {
    pub fn bind(&self, bus: Arc<CommandBus>) {
        let _ = self.bus.set(bus);
    }
}

impl DeliveryObserver for SpaceAfterDelivery {
    fn delivered(&self, destination: DestinationId) {
        let Some(bus) = self.bus.get().cloned() else {
            return;
        };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        runtime.spawn(async move {
            // A correct delivery is the strongest proof that the destination works: it clears
            // a sticky `Unavailable` (a failed test, a write error) even when the volume never
            // unmounted and the monitor gets no mount event.
            if let Err(e) = bus
                .dispatch(ObserveDestination {
                    destination,
                    observation: DestinationObservation::Connected,
                })
                .await
            {
                tracing::debug!(%destination, error = %e, "destination status after delivery not recorded");
            }
            // *Este Mac* is measured by the monitor of the repository every minute.
            if destination == THIS_MAC_DESTINATION {
                return;
            }
            let subject = SpaceSubject::Destination(destination);
            if let Err(e) = bus
                .dispatch(CheckSpaceNow {
                    subject: SpaceSubjectRefDto::of(subject),
                })
                .await
            {
                tracing::debug!(%destination, error = %e, "space after delivery not measured");
            }
        });
    }
}

/// `destination://progress` at most every 100 ms (an empty list when nothing is delivered).
pub struct ProgressHub {
    emitter: Arc<dyn UiEmitter>,
    live: Mutex<(HashMap<String, DeliveryProgressDto>, Option<Instant>)>,
}

impl ProgressHub {
    const EVERY: Duration = Duration::from_millis(100);

    #[must_use]
    pub fn new(emitter: Arc<dyn UiEmitter>) -> Self {
        Self {
            emitter,
            live: Mutex::new((HashMap::new(), None)),
        }
    }

    fn emit(&self, force: bool) {
        let snapshot = {
            let mut live = lock(&self.live);
            let due = live.1.is_none_or(|at| at.elapsed() >= Self::EVERY);
            if !force && !due {
                return;
            }
            live.1 = Some(Instant::now());
            live.0.values().cloned().collect::<Vec<_>>()
        };
        self.emitter.emit(UiEvent::DeliveryProgress(snapshot));
    }
}

impl DeliveryProgressSink for ProgressHub {
    fn publish(&self, progress: DeliveryProgressDto) {
        lock(&self.live)
            .0
            .insert(progress.destination_id.clone(), progress);
        self.emit(false);
    }

    fn finished(&self, destination: DestinationId) {
        let removed = lock(&self.live)
            .0
            .remove(&destination.to_string())
            .is_some();
        if removed {
            self.emit(true);
        }
    }
}

/// `transfer://progress` at most every 100 ms (an empty list when nothing is transferred).
pub struct TransferHub {
    emitter: Arc<dyn UiEmitter>,
    live: Mutex<(HashMap<String, TransferProgressDto>, Option<Instant>)>,
}

impl TransferHub {
    const EVERY: Duration = Duration::from_millis(100);

    #[must_use]
    pub fn new(emitter: Arc<dyn UiEmitter>) -> Self {
        Self {
            emitter,
            live: Mutex::new((HashMap::new(), None)),
        }
    }

    fn emit(&self, force: bool) {
        let snapshot = {
            let mut live = lock(&self.live);
            let due = live.1.is_none_or(|at| at.elapsed() >= Self::EVERY);
            if !force && !due {
                return;
            }
            live.1 = Some(Instant::now());
            live.0.values().cloned().collect::<Vec<_>>()
        };
        self.emitter.emit(UiEvent::TransferProgress(snapshot));
    }
}

impl TransferProgressSink for TransferHub {
    fn publish(&self, progress: TransferProgressDto) {
        lock(&self.live)
            .0
            .insert(progress.transfer_id.clone(), progress);
        self.emit(false);
    }

    fn finished(&self, transfer: TransferId) {
        let removed = lock(&self.live).0.remove(&transfer.to_string()).is_some();
        if removed {
            self.emit(true);
        }
    }
}

/// Everything built before the buses.
pub struct StorageParts {
    pub ctx: StorageContext,
    pub volumes: Arc<dyn VolumeWatcher>,
    pub registry: Arc<DestinationRegistry>,
    /// Reads a version from whichever destination holds it (restore, explorer, files…).
    pub read_store: Arc<CatalogReadStore>,
    pub observer: Arc<SpaceAfterDelivery>,
    /// One writer per destination: the deliveries, the transfers and the runs that write a
    /// deduplicated repository (ADR-013 §3) share them.
    pub locks: Arc<DestinationLocks>,
    /// The deduplicated repositories (ADR-013): writes, reads, retention and compaction.
    pub dedup: Arc<arka_infrastructure::dedup::DedupService>,
    compaction: CompactionHandle,
    compaction_requests: Mutex<
        Option<
            mpsc::UnboundedReceiver<(
                DestinationId,
                arka_application::storage::ports::CompactionReason,
            )>,
        >,
    >,
    sync: Arc<SyncHandle>,
    requests: Mutex<Option<mpsc::UnboundedReceiver<Option<DestinationId>>>>,
    transfers: Arc<TransferHandle>,
    transfer_requests: Mutex<Option<mpsc::UnboundedReceiver<TransferId>>>,
    emitter: Arc<dyn UiEmitter>,
}

/// What `prepare` needs.
pub struct StorageInputs {
    pub this_mac: Arc<VolumeDestination>,
    pub staging: Arc<dyn StagingArea>,
    pub secrets: Arc<dyn SecretStore>,
    pub clock: Arc<dyn Clock>,
    pub calendar: Arc<dyn FireCalendar>,
    /// Testers of the accesses (the key a remote destination presents).
    pub connectors: Arc<arka_application::ports::ConnectorRegistry>,
    pub emitter: Arc<dyn UiEmitter>,
    /// `None`: the volumes of this computer (polled); tests inject a `StaticVolumeWatcher`.
    pub volumes: Option<Arc<dyn VolumeWatcher>>,
    /// This installation as the holder of the lock of a deduplicated repository.
    pub dedup_owner: arka_application::storage::objects::LockOwner,
    /// Where the index caches of the deduplicated repositories live.
    pub dedup_cache_root: std::path::PathBuf,
    /// The bandwidth limits of the network destinations (SDD §10.17).
    pub governor: Arc<dyn arka_application::ports::BandwidthGovernor>,
    /// `arka-restore` of this system, for the repositories of the volumes (SDD §16.4).
    pub restore_tool: Option<std::path::PathBuf>,
}

/// Builds the ports of the Storage context.
pub async fn prepare(
    p: &Persistence,
    inputs: StorageInputs,
    cancel: &CancellationToken,
) -> StorageParts {
    let volumes: Arc<dyn VolumeWatcher> = match inputs.volumes {
        Some(v) => v,
        None => SystemVolumeWatcher::start(cancel.clone()).await,
    };
    let registry = Arc::new(
        DestinationRegistry::new(
            inputs.this_mac.clone(),
            volumes.clone(),
            inputs.secrets.clone(),
        )
        .with_governor(inputs.governor.clone()),
    );
    // `age` per destination: copies sealed with the public key; the identities the
    // user unlocks are kept for a while (SDD §16.1).
    let staging_root = inputs.this_mac.config().staging_root.clone();
    // Debug builds (including the end-to-end tests) may lower scrypt: a slow CI runner
    // estimates a ~1 s sealing as >30 s of work when decrypting and age refuses it. Release
    // builds always use age's calibrated work factor.
    #[cfg(debug_assertions)]
    let encryptor: Arc<dyn Encryptor> = {
        let factor = std::env::var("ARKA_AGE_WORK_FACTOR")
            .ok()
            .and_then(|v| v.parse::<u8>().ok());
        match factor {
            Some(log_n) => Arc::new(AgeEncryptor::with_work_factor(log_n)),
            None => Arc::new(AgeEncryptor::new()),
        }
    };
    #[cfg(not(debug_assertions))]
    let encryptor: Arc<dyn Encryptor> = Arc::new(AgeEncryptor::new());
    let keys = Arc::new(DestinationKeys::new(
        encryptor.clone(),
        inputs.secrets.clone(),
        inputs.clock.clone(),
    ));
    // "Contraseña recordada" is kept in memory: ask the keychain once (its presence only),
    // never on every `ListDestinations`.
    if let Ok(destinations) = p.destinations.list().await {
        let encrypted: Vec<_> = destinations
            .iter()
            .filter(|d| d.encryption().is_some())
            .map(|d| d.id())
            .collect();
        keys.seed_remembered(&encrypted).await;
    }
    let read_store = Arc::new(
        CatalogReadStore::new(registry.clone(), p.destinations.clone())
            .with_keys(keys.clone(), staging_root.join("decrypted")),
    );
    // What a previous session left decrypted.
    read_store.purge_decrypted().await;
    let (sync, requests) = SyncHandle::channel();
    let sync = Arc::new(sync);
    let (transfers, transfer_requests) = TransferHandle::channel();
    let transfers = Arc::new(transfers);
    let observer = Arc::new(SpaceAfterDelivery::default());
    // One writer per destination: the deliveries, the transfers, the incremental writes and
    // the compactions share the locks.
    let locks = Arc::new(DestinationLocks::default());
    // The deduplicated repositories (ADR-013): the lock of each repository for this
    // installation, and the index caches next to the staging.
    let dedup = Arc::new(
        arka_infrastructure::dedup::DedupService::new(
            arka_infrastructure::dedup::DedupServiceDeps {
                stores: registry.clone(),
                destination_locks: locks.clone(),
                repository_locks: Arc::new(arka_infrastructure::destinations::ObjectLocks),
                owner: inputs.dedup_owner,
                cache_root: inputs.dedup_cache_root,
                keys: Arc::new(arka_infrastructure::dedup::KeychainDedupKeys::new(
                    inputs.secrets.clone(),
                )),
                destination_keys: Some(keys.clone()),
                clock: inputs.clock.clone(),
            },
        )
        .with_restore_tool(inputs.restore_tool),
    );
    let (compaction, compaction_requests) = CompactionHandle::channel();
    let ctx = StorageContext {
        destinations: p.destinations.clone(),
        stores: registry.clone(),
        volumes: volumes.clone(),
        reader: p.destinations.clone(),
        space: Arc::new(SqliteSpaceRepository::new(p.db.clone())),
        plans: p.plans.clone(),
        servers: p.servers.clone(),
        versions: p.versions.clone(),
        outbox: p.outbox.clone(),
        secrets: inputs.secrets,
        staging: inputs.staging,
        this_mac: inputs.this_mac,
        encryptor: Arc::new(SealingCopies::new(encryptor)),
        keys,
        stats: Arc::new(arka_infrastructure::storage::SqliteDestinationStats::new(
            p.db.clone(),
        )),
        probe: Arc::new(FileSpeedProbe::new(staging_root.join("probe"))),
        sync: sync.clone(),
        observer: observer.clone(),
        clock: inputs.clock,
        connectors: inputs.connectors,
        calendar: inputs.calendar,
        transfers: p.transfers.clone(),
        transfer_runtime: transfers.clone(),
        repositories: dedup.clone(),
        compaction: Arc::new(compaction.clone()),
    };
    StorageParts {
        ctx,
        volumes,
        registry,
        read_store,
        observer,
        locks,
        dedup,
        compaction,
        compaction_requests: Mutex::new(Some(compaction_requests)),
        sync,
        requests: Mutex::new(Some(requests)),
        transfers,
        transfer_requests: Mutex::new(Some(transfer_requests)),
        emitter: inputs.emitter,
    }
}

impl StorageParts {
    /// The synchronizer and the monitor of the destinations, once the buses exist.
    pub fn start(
        &self,
        p: &Persistence,
        bus: Arc<CommandBus>,
        power: Arc<dyn PowerGuard>,
        notifier: Option<Arc<dyn Notifier>>,
        cancel: &CancellationToken,
    ) -> Vec<JoinHandle<()>> {
        self.observer.bind(bus.clone());
        let mut tasks = Vec::new();
        let lines: Arc<ProgressHub> = Arc::new(ProgressHub::new(self.emitter.clone()));
        let synchronizer = Arc::new(CopySynchronizer::new(self.ctx.clone(), lines.clone()));
        // One writer per destination: the deliveries, the transfers and the deduplicated
        // writes of the runs share the locks.
        let locks = self.locks.clone();
        let runtime = Arc::new(
            SyncRuntime::new(synchronizer, power.clone(), self.ctx.clock.clone())
                .with_locks(locks.clone()),
        );
        if let Some(requests) = lock(&self.requests).take() {
            tasks.push(tokio::spawn(runtime.run(requests, cancel.clone())));
        }
        let service = Arc::new(DestinationTransferService::new(
            self.ctx.clone(),
            Arc::new(TransferHub::new(self.emitter.clone())),
            lines,
        ));
        let runner = Arc::new(TransferRunner::new(
            service,
            p.transfers.clone(),
            locks,
            power.clone(),
            self.ctx.clock.clone(),
            &self.transfers,
        ));
        if let Some(requests) = lock(&self.transfer_requests).take() {
            tasks.push(tokio::spawn(runner.run(requests, cancel.clone())));
        }
        // The compactions of the deduplicated repositories (SDD §10.16).
        let compactor = Arc::new(arka_application::storage::RepositoryCompactor::new(
            self.ctx.clone(),
        ));
        let compactions = Arc::new(CompactionRuntime::new(
            compactor,
            power.clone(),
            self.compaction.clone(),
        ));
        if let Some(requests) = lock(&self.compaction_requests).take() {
            tasks.push(tokio::spawn(compactions.run(requests, cancel.clone())));
        }
        let monitor = Arc::new(DestinationMonitor::new(DestinationMonitorDeps {
            bus,
            destinations: p.destinations.clone(),
            stores: self.registry.clone(),
            volumes: self.volumes.clone(),
            plans: p.plans.clone(),
            versions: p.versions.clone(),
            runs: p.runs.clone(),
            sync: self.sync.clone(),
            notifier,
            clock: self.ctx.clock.clone(),
        }));
        tasks.push(tokio::spawn(monitor.run(cancel.clone())));
        tasks
    }
}
