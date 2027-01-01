//! Backend → UI events (SDD §15, the contract of `ui/src/lib/contracts.ts`), independent of Tauri.
//!
//! | Event | Payload | Source |
//! |---|---|---|
//! | `run://progress` | `RunProgressDto[]` | progress sampler, every 100 ms while runs are active |
//! | `run://state` | `RunStateEvent` | `Run*` domain events |
//! | `server://health` | `ServerHealthEvent` | every probe of the `HealthMonitor` |
//! | `repository://status` | `RepositoryStatusEvent` | every 60 s and when it changes |
//! | `readmodel://invalidated` | `ReadModelInvalidatedEvent` | every projected domain event |
//! | `restore://progress` | `RestoreProgressDto[]` | restore progress sampler, every 100 ms while restore items run |
//! | `restore://state` | `RestoreStateEvent` | `Restore*` domain events |
//! | `containers://metrics` | `ContainerMetricsEvent` | container monitor, ≤ 1 every 2 s per watched server |
//! | `containers://connection` | `ContainerConnectionEvent` | container monitor, on every change |
//! | `explorer://progress` | `ExplorerProgressDto[]` | explorer sampler, every 100 ms while a conversion changes |
//! | `files://transfers` | `FsTransferDto[]` | transfer queue of the file explorer, ≤ 5 Hz while it changes |
//!
//! The [`UiEmitter`] is the port: the Tauri app emits to the webview (and the tray), the
//! tests record.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::dto::{
    Health, ReadModelInvalidatedEvent, RepositoryStatusEvent, RestoreProgressDto,
    RestoreStateEvent, RunProgressDto, RunStateEvent, ServerHealthEvent,
};
use arka_application::execution::RestoreProgress;
use arka_application::ports::{DestinationStore, HealthReport, SchematicReader, StoreError};
use arka_application::projections::invalidated_keys;
use arka_domain::DomainEvent;
use arka_domain::inventory::ServerHealth;
use arka_domain::shared::ServerId;
use arka_infrastructure::events::EventEnvelope;
use arka_infrastructure::persistence::SchematicProjector;
use arka_infrastructure::scheduling::{HealthMonitor, ReportObserver, Scheduler};
use arka_time::Timestamp;
use tokio::sync::{Notify, broadcast};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use tokio_util::sync::CancellationToken;

/// `run://progress`.
pub const RUN_PROGRESS: &str = "run://progress";
/// `run://state`.
pub const RUN_STATE: &str = "run://state";
/// `server://health`.
pub const SERVER_HEALTH: &str = "server://health";
/// `repository://status`.
pub const REPOSITORY_STATUS: &str = "repository://status";
/// `readmodel://invalidated`.
pub const READMODEL_INVALIDATED: &str = "readmodel://invalidated";
/// Window over which the `readmodel://invalidated` keys of a burst are coalesced.
pub const INVALIDATION_COALESCE: Duration = Duration::from_millis(150);
/// `restore://progress`.
pub const RESTORE_PROGRESS: &str = "restore://progress";
/// `restore://state`.
pub const RESTORE_STATE: &str = "restore://state";
/// `containers://metrics` (telemetry of the container monitor).
pub const CONTAINERS_METRICS: &str = "containers://metrics";
/// `containers://connection`.
pub const CONTAINERS_CONNECTION: &str = "containers://connection";
/// `explorer://progress`.
pub const EXPLORER_PROGRESS: &str = "explorer://progress";
/// `files://transfers` (the queue of the file explorer).
pub const FILES_TRANSFERS: &str = "files://transfers";
/// `destination://progress` (deliveries of the copy synchronizer, SDD §10.6).
pub const DESTINATION_PROGRESS: &str = "destination://progress";
/// The transfers between destinations in flight (SDD §6.11.2).
pub const TRANSFER_PROGRESS: &str = "transfer://progress";
/// `app://notification` (a system notification was shown, SDD §15).
pub const APP_NOTIFICATION: &str = "app://notification";
/// `app://navigate` (the user clicked a system notification).
pub const APP_NAVIGATE: &str = "app://navigate";
/// `update://status` (the updates of Arka, SDD §16.3).
pub const UPDATE_STATUS: &str = "update://status";

/// An event for the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum UiEvent {
    RunProgress(Vec<RunProgressDto>),
    RunState(RunStateEvent),
    ServerHealth(ServerHealthEvent),
    RepositoryStatus(RepositoryStatusEvent),
    ReadModelInvalidated(ReadModelInvalidatedEvent),
    /// Items of the restores in progress (≤ 10 Hz).
    RestoreProgress(Vec<RestoreProgressDto>),
    /// Every transition of a restore job or of one of its items.
    RestoreState(RestoreStateEvent),
    /// Conversions of the data explorer that advanced (≤ 10 Hz) or ended.
    ExplorerProgress(Vec<arka_application::dto::ExplorerProgressDto>),
    /// Metrics of the containers of a watched server (telemetry, never stored).
    ContainerMetrics(arka_application::containers::dto::ContainerMetricsEvent),
    /// The connection of the container monitor to a server.
    ContainerConnection(arka_application::containers::dto::ContainerConnectionEvent),
    /// A system notification was shown (RF-21): the UI toasts it too.
    AppNotification(arka_application::ops::dto::AppNotificationDto),
    /// The user clicked a system notification: open its detail.
    AppNavigate(arka_application::ops::dto::AppNavigateDto),
    /// The whole transfer queue of the file explorer (SDD §14.12), whenever it changes.
    FileTransfers(Vec<arka_application::files::dto::FsTransferDto>),
    /// The deliveries of the copy synchronizer in flight (≤ 10 Hz; empty when they end).
    DeliveryProgress(Vec<arka_application::storage::dto::DeliveryProgressDto>),
    /// The transfers between destinations in flight (≤ 10 Hz; empty when they end).
    TransferProgress(Vec<arka_application::storage::dto::TransferProgressDto>),
    /// The update of Arka changed state or its download advanced (≤ 10 Hz).
    UpdateStatus(crate::updates::UpdateStatusDto),
}

impl UiEvent {
    /// The event name of the contract (`run://state`…).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::RunProgress(_) => RUN_PROGRESS,
            Self::RunState(_) => RUN_STATE,
            Self::ServerHealth(_) => SERVER_HEALTH,
            Self::RepositoryStatus(_) => REPOSITORY_STATUS,
            Self::ReadModelInvalidated(_) => READMODEL_INVALIDATED,
            Self::RestoreProgress(_) => RESTORE_PROGRESS,
            Self::RestoreState(_) => RESTORE_STATE,
            Self::ExplorerProgress(_) => EXPLORER_PROGRESS,
            Self::ContainerMetrics(_) => CONTAINERS_METRICS,
            Self::ContainerConnection(_) => CONTAINERS_CONNECTION,
            Self::AppNotification(_) => APP_NOTIFICATION,
            Self::AppNavigate(_) => APP_NAVIGATE,
            Self::FileTransfers(_) => FILES_TRANSFERS,
            Self::DeliveryProgress(_) => DESTINATION_PROGRESS,
            Self::TransferProgress(_) => TRANSFER_PROGRESS,
            Self::UpdateStatus(_) => UPDATE_STATUS,
        }
    }

    /// The payload as JSON (`camelCase`, as the generated bindings expect).
    pub fn payload(&self) -> serde_json::Result<serde_json::Value> {
        match self {
            Self::RunProgress(p) => serde_json::to_value(p),
            Self::RunState(p) => serde_json::to_value(p),
            Self::ServerHealth(p) => serde_json::to_value(p),
            Self::RepositoryStatus(p) => serde_json::to_value(p),
            Self::ReadModelInvalidated(p) => serde_json::to_value(p),
            Self::RestoreProgress(p) => serde_json::to_value(p),
            Self::RestoreState(p) => serde_json::to_value(p),
            Self::ExplorerProgress(p) => serde_json::to_value(p),
            Self::ContainerMetrics(p) => serde_json::to_value(p),
            Self::ContainerConnection(p) => serde_json::to_value(p),
            Self::AppNotification(p) => serde_json::to_value(p),
            Self::AppNavigate(p) => serde_json::to_value(p),
            Self::FileTransfers(p) => serde_json::to_value(p),
            Self::DeliveryProgress(p) => serde_json::to_value(p),
            Self::TransferProgress(p) => serde_json::to_value(p),
            Self::UpdateStatus(p) => serde_json::to_value(p),
        }
    }
}

/// Port: delivers events to the UI. Must not block (it is called from async tasks).
pub trait UiEmitter: Send + Sync {
    fn emit(&self, event: UiEvent);
}

/// Discards every event (headless runs).
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopEmitter;

impl UiEmitter for NoopEmitter {
    fn emit(&self, _event: UiEvent) {}
}

/// Keeps every event in memory (tests and diagnostics).
#[derive(Debug, Default)]
pub struct RecordingEmitter {
    events: Mutex<Vec<UiEvent>>,
}

impl RecordingEmitter {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Every event emitted so far.
    #[must_use]
    pub fn events(&self) -> Vec<UiEvent> {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// How many events with this name were emitted.
    #[must_use]
    pub fn count(&self, name: &str) -> usize {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .filter(|e| e.name() == name)
            .count()
    }
}

impl UiEmitter for RecordingEmitter {
    fn emit(&self, event: UiEvent) {
        self.events
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(event);
    }
}

/// Sends every event to several emitters (webview + tray).
pub struct FanoutEmitter(pub Vec<Arc<dyn UiEmitter>>);

impl UiEmitter for FanoutEmitter {
    fn emit(&self, event: UiEvent) {
        if let Some((last, rest)) = self.0.split_last() {
            for emitter in rest {
                emitter.emit(event.clone());
            }
            last.emit(event);
        }
    }
}

/// Every query key, for a subscriber that lost events (`Lagged`): the UI refetches all.
#[must_use]
pub fn all_query_keys() -> Vec<Vec<String>> {
    [
        "schematic",
        "plan",
        "plans",
        "servers",
        "serverGroups",
        "versions",
        "activity",
        "settings",
        "restores",
        "restore",
        "containers",
        "space",
        "alerts",
        "destinations",
        "transfers",
        "dedupRepository",
        "planStats",
        "storageGrowth",
        "runOutcomes",
        "drills",
        "tray",
        "deferred",
        "daily",
        "calendar",
        "git",
        "files",
        "verification",
        "diagnostics",
        "bandwidth",
    ]
    .iter()
    .map(|k| vec![(*k).to_owned()])
    .collect()
}

const fn changes_schedules(event: &DomainEvent) -> bool {
    matches!(
        event,
        DomainEvent::PlanCreated { .. }
            | DomainEvent::PlanUpdated { .. }
            | DomainEvent::PlanEnabled { .. }
            | DomainEvent::PlanDisabled { .. }
            | DomainEvent::PlanDeleted { .. }
    )
}

const fn changes_repository(event: &DomainEvent) -> bool {
    matches!(
        event,
        DomainEvent::VersionRecorded { .. } | DomainEvent::VersionDeleted { .. }
    )
}

/// A server whose accesses changed: probe it now instead of waiting for the next round.
const fn server_to_probe(event: &DomainEvent) -> Option<ServerId> {
    match event {
        DomainEvent::ServerRegistered { server_id, .. }
        | DomainEvent::ServerUpdated { server_id, .. }
        | DomainEvent::AccessAdded { server_id, .. }
        | DomainEvent::AccessRemoved { server_id, .. } => Some(*server_id),
        _ => None,
    }
}

/// What the domain-event bridge drives besides the emitter.
#[derive(Clone)]
pub struct BridgeTargets {
    pub emitter: Arc<dyn UiEmitter>,
    pub scheduler: Arc<Scheduler>,
    pub health: Arc<HealthMonitor>,
    /// Wakes the repository monitor up (a version was recorded or deleted).
    pub repository: Arc<Notify>,
}

/// `EventBus` subscriber → `run://state` + `readmodel://invalidated`; `Plan*` →
/// `scheduler.refresh()`. Bursts of invalidation keys are coalesced for
/// [`INVALIDATION_COALESCE`]; run/restore state, health, scheduler and repository
/// notifications stay immediate. Ends when the bus closes or `cancel` fires.
pub fn spawn_domain_bridge(
    events: broadcast::Receiver<EventEnvelope>,
    targets: BridgeTargets,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    spawn_domain_bridge_with_window(events, targets, cancel, INVALIDATION_COALESCE)
}

fn spawn_domain_bridge_with_window(
    mut events: broadcast::Receiver<EventEnvelope>,
    targets: BridgeTargets,
    cancel: CancellationToken,
    window: Duration,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut pending: BTreeSet<Vec<String>> = BTreeSet::new();
        let mut flush_at: Option<tokio::time::Instant> = None;
        loop {
            let deadline = flush_at;
            let received = tokio::select! {
                biased;
                () = cancel.cancelled() => {
                    flush_invalidations(&targets.emitter, &mut pending);
                    break;
                }
                received = events.recv() => received,
                () = sleep_until_opt(deadline) => {
                    flush_invalidations(&targets.emitter, &mut pending);
                    flush_at = None;
                    continue;
                }
            };
            match received {
                Ok(envelope) => {
                    let keys = forward(&envelope.event, &targets);
                    if !keys.is_empty() {
                        pending.extend(keys);
                        if flush_at.is_none() {
                            flush_at = Some(tokio::time::Instant::now() + window);
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "UI bridge lagged; invalidating every read model");
                    // The keys already waiting go too: some (a plan, a destination) are not
                    // under the roots of `all_query_keys`.
                    pending.extend(all_query_keys());
                    flush_at = None;
                    flush_invalidations(&targets.emitter, &mut pending);
                    targets.scheduler.refresh();
                    targets.repository.notify_one();
                }
                Err(broadcast::error::RecvError::Closed) => {
                    flush_invalidations(&targets.emitter, &mut pending);
                    break;
                }
            }
        }
        tracing::debug!("UI bridge stopped");
    })
}

async fn sleep_until_opt(deadline: Option<tokio::time::Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// Emits the union of the keys collected in the window (one event, no duplicates and no
/// key already covered by a shorter prefix).
fn flush_invalidations(emitter: &Arc<dyn UiEmitter>, pending: &mut BTreeSet<Vec<String>>) {
    if pending.is_empty() {
        return;
    }
    let keys = coalesce_keys(std::mem::take(pending));
    emitter.emit(UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
        keys,
    }));
}

/// Exact duplicates collapse; a key also collapses into a shorter key that is its prefix
/// (`['plan']` covers `['plan', id]`) because react-query invalidates by prefix. Different
/// keys are never merged (`plan` is not a prefix of `plans`).
#[must_use]
pub fn coalesce_keys<I>(keys: I) -> Vec<Vec<String>>
where
    I: IntoIterator<Item = Vec<String>>,
{
    let mut keys: Vec<Vec<String>> = keys.into_iter().collect();
    keys.sort();
    keys.dedup();
    let all = keys.clone();
    keys.into_iter()
        .filter(|key| {
            !all.iter()
                .any(|candidate| candidate.len() < key.len() && key.starts_with(candidate))
        })
        .collect()
}

/// Emits the state events that are not coalesced and returns the read-model keys to batch.
fn forward(event: &DomainEvent, targets: &BridgeTargets) -> Vec<Vec<String>> {
    if let Some(state) = RunStateEvent::from_event(event) {
        targets.emitter.emit(UiEvent::RunState(state));
    }
    if let Some(state) = RestoreStateEvent::from_event(event) {
        targets.emitter.emit(UiEvent::RestoreState(state));
    }
    if changes_schedules(event) {
        targets.scheduler.refresh();
    }
    if changes_repository(event) {
        targets.repository.notify_one();
    }
    if let Some(server) = server_to_probe(event) {
        let health = targets.health.clone();
        tokio::spawn(async move {
            if let Err(e) = health.check(server).await {
                tracing::warn!(server_id = %server, error = %e, "health probe failed");
            }
        });
    }
    invalidated_keys(event)
}

/// Observer of the `HealthMonitor`: stores the latency in the schematic read model and emits
/// `server://health` after every probe. `offline_since` is the start of the current outage
/// (from the read model when the app starts during one).
pub fn health_observer(
    emitter: Arc<dyn UiEmitter>,
    projector: Arc<SchematicProjector>,
    reader: Arc<dyn SchematicReader>,
) -> ReportObserver {
    let outages: Arc<Mutex<HashMap<ServerId, Timestamp>>> = Arc::default();
    Arc::new(move |server: ServerId, report: HealthReport| {
        let (emitter, projector, reader, outages) = (
            emitter.clone(),
            projector.clone(),
            reader.clone(),
            outages.clone(),
        );
        tokio::spawn(async move {
            if let Err(e) = projector.record_latency(server, report.latency_ms).await {
                tracing::warn!(server_id = %server, error = %e, "latency not recorded");
            }
            let offline_since = if report.health == ServerHealth::Offline {
                let known = outages
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&server)
                    .copied();
                let since = match known {
                    Some(at) => at,
                    None => reader
                        .server(server)
                        .await
                        .ok()
                        .flatten()
                        .and_then(|row| row.offline_since)
                        .unwrap_or_else(Timestamp::now),
                };
                outages
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(server, since);
                Some(since)
            } else {
                outages
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&server);
                None
            };
            emitter.emit(UiEvent::ServerHealth(ServerHealthEvent::new(
                server,
                Health::from(report.health),
                report.latency_ms,
                offline_since,
            )));
        });
    })
}

/// `restore://progress` every `interval` while restore items are in flight (and one empty
/// sample right after the last one ends, so the UI can clear it). Idle it sleeps on `wake`
/// until an item opens: no 10 Hz timer in the background.
pub fn spawn_restore_progress_sampler(
    progress: Arc<RestoreProgress>,
    emitter: Arc<dyn UiEmitter>,
    interval: Duration,
    wake: Option<Arc<Notify>>,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    const IDLE_FALLBACK: Duration = Duration::from_secs(60);
    tokio::spawn(async move {
        let mut was_active = false;
        loop {
            let sample = progress.snapshot();
            let active = !sample.is_empty();
            if active || was_active {
                emitter.emit(UiEvent::RestoreProgress(sample));
            }
            was_active = active;
            if active || wake.is_none() {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    () = tokio::time::sleep(interval) => {}
                }
            } else if let Some(wake) = &wake {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    () = wake.notified() => {}
                    () = tokio::time::sleep(IDLE_FALLBACK) => {}
                }
            }
        }
    })
}

/// `repository://status` every `every` and when a version is recorded or deleted (only if
/// it changed). Each pass also measures *Este Mac* for the space watch (`CheckSpaceNow`,
/// SDD §10.9): its transitions reach the activity log and the notification centre.
pub fn spawn_repository_monitor(
    store: Arc<dyn DestinationStore>,
    reader: Arc<dyn SchematicReader>,
    emitter: Arc<dyn UiEmitter>,
    space: Arc<dyn arka_application::space::ports::SpaceChecker>,
    signal: Arc<Notify>,
    every: Duration,
    cancel: CancellationToken,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(every);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last: Option<RepositoryStatusEvent> = None;
        loop {
            let periodic = tokio::select! {
                biased;
                () = cancel.cancelled() => break,
                _ = ticker.tick() => true,
                () = signal.notified() => false,
            };
            let status = match store.status().await {
                Ok(status) => Some(status),
                Err(StoreError::Unavailable(_)) => None,
                Err(e) => {
                    tracing::warn!(error = %e, "repository status unavailable");
                    None
                }
            };
            let used = reader
                .repository_usage()
                .await
                .map(|u| u.used_bytes.bytes())
                .unwrap_or_default();
            let event = RepositoryStatusEvent {
                mounted: status.as_ref().is_some_and(|s| s.mounted),
                free_bytes: status.as_ref().map_or(0, |s| s.free.bytes()),
                used_by_arka_bytes: used,
            };
            if periodic || last.as_ref() != Some(&event) {
                emitter.emit(UiEvent::RepositoryStatus(event));
                last = Some(event);
            }
            if let Err(e) = space.check(arka_domain::ops::SpaceSubject::ThisMac).await {
                tracing::debug!(error = %e, "space of this Mac not measured");
            }
        }
        tracing::debug!("repository monitor stopped");
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    #[test]
    fn names_match_the_contract() {
        let state = UiEvent::RunProgress(vec![]);
        assert_eq!(state.name(), "run://progress");
        assert_eq!(state.payload().unwrap(), serde_json::json!([]));
        let inv = UiEvent::ReadModelInvalidated(ReadModelInvalidatedEvent {
            keys: vec![vec!["schematic".into()]],
        });
        assert_eq!(inv.name(), "readmodel://invalidated");
        assert_eq!(
            inv.payload().unwrap(),
            serde_json::json!({ "keys": [["schematic"]] })
        );
        let repo = UiEvent::RepositoryStatus(RepositoryStatusEvent {
            mounted: true,
            free_bytes: 1,
            used_by_arka_bytes: 2,
        });
        assert_eq!(
            repo.payload().unwrap(),
            serde_json::json!({ "mounted": true, "freeBytes": 1, "usedByArkaBytes": 2 })
        );
    }

    #[test]
    fn restore_events_have_their_names_and_payloads() {
        use arka_application::dto::{RestorePhaseDto, RestoreStateDto};
        use arka_domain::restore::{RestoreEvent, RestorePhase};
        use arka_domain::shared::{RestoreId, RestoreItemId};
        let (restore, item) = (RestoreId::new(), RestoreItemId::new());
        let state = RestoreStateEvent::from_event(&DomainEvent::Restore(
            RestoreEvent::RestoreItemPhaseStarted {
                restore_id: restore,
                item_id: item,
                phase: RestorePhase::Restoring,
                occurred_at: Timestamp::now(),
            },
        ))
        .unwrap();
        assert_eq!(state.state, RestoreStateDto::Running);
        assert_eq!(state.phase, Some(RestorePhaseDto::Restoring));
        let event = UiEvent::RestoreState(state);
        assert_eq!(event.name(), "restore://state");
        let payload = event.payload().unwrap();
        assert_eq!(payload["restoreId"], restore.to_string());
        assert_eq!(payload["itemId"], item.to_string());
        assert_eq!(payload["phase"], "restoring");
        let progress = UiEvent::RestoreProgress(vec![]);
        assert_eq!(progress.name(), "restore://progress");
        assert_eq!(progress.payload().unwrap(), serde_json::json!([]));
        assert!(all_query_keys().contains(&vec!["restores".to_owned()]));
    }

    #[tokio::test(start_paused = true)]
    async fn the_restore_sampler_emits_while_items_run() {
        use arka_application::execution::RestoreSample;
        use arka_application::testing::FixedClock;
        use arka_domain::restore::RestorePhase;
        use arka_domain::shared::{RestoreId, RestoreItemId};
        let wake = Arc::new(Notify::new());
        let progress = Arc::new(
            RestoreProgress::new(Arc::new(FixedClock::default())).with_activity_notifier({
                let wake = wake.clone();
                move || wake.notify_one()
            }),
        );
        let emitter = Arc::new(RecordingEmitter::new());
        let cancel = CancellationToken::new();
        let task = spawn_restore_progress_sampler(
            progress.clone(),
            emitter.clone(),
            Duration::from_millis(100),
            Some(wake),
            cancel.clone(),
        );
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert_eq!(emitter.count(RESTORE_PROGRESS), 0, "nothing while idle");
        let sink = progress.open(RestoreId::new(), RestoreItemId::new(), None, None);
        sink.publish(RestoreSample::phase_start(RestorePhase::Restoring));
        tokio::time::sleep(Duration::from_millis(250)).await;
        let busy = emitter.count(RESTORE_PROGRESS);
        assert!(busy >= 2, "{busy}");
        drop(sink);
        tokio::time::sleep(Duration::from_millis(350)).await;
        assert_eq!(
            emitter.count(RESTORE_PROGRESS),
            busy + 1,
            "one empty sample, then quiet"
        );
        cancel.cancel();
        task.await.unwrap();
    }

    #[test]
    fn recording_and_fanout() {
        let a = Arc::new(RecordingEmitter::new());
        let b = Arc::new(RecordingEmitter::new());
        let fan = FanoutEmitter(vec![a.clone(), b.clone()]);
        fan.emit(UiEvent::RunProgress(vec![]));
        assert_eq!(a.count(RUN_PROGRESS), 1);
        assert_eq!(b.events().len(), 1);
        assert!(all_query_keys().contains(&vec!["plan".to_owned()]));
    }

    #[test]
    fn coalesce_keys_dedupes_and_collapses_prefixes_but_not_similar_keys() {
        let keys = coalesce_keys(vec![
            vec!["plan".to_owned(), "p1".to_owned()],
            vec!["plan".to_owned()],
            vec!["plan".to_owned(), "p1".to_owned()],
            vec!["plans".to_owned()],
            vec!["schematic".to_owned()],
            vec!["schematic".to_owned()],
        ]);
        assert_eq!(
            keys,
            vec![
                vec!["plan".to_owned()],
                vec!["plans".to_owned()],
                vec!["schematic".to_owned()],
            ]
        );
    }

    struct OnlineProbe;

    #[async_trait::async_trait]
    impl arka_application::ports::HealthProbe for OnlineProbe {
        async fn probe(&self, _server: &arka_domain::inventory::Server) -> HealthReport {
            HealthReport {
                health: ServerHealth::Online,
                latency_ms: Some(1),
            }
        }
    }

    fn bridge_targets(emitter: Arc<RecordingEmitter>) -> BridgeTargets {
        use arka_application::testing::TestEnv;
        use arka_infrastructure::scheduling::MemoryFireLog;

        let env = TestEnv::new();
        BridgeTargets {
            emitter,
            scheduler: Arc::new(Scheduler::new(
                env.plans.clone(),
                Arc::new(env.commands()),
                env.clock.clone(),
                Arc::new(MemoryFireLog::default()),
            )),
            health: Arc::new(HealthMonitor::new(
                env.servers.clone(),
                Arc::new(OnlineProbe),
                env.clock.clone(),
            )),
            repository: Arc::new(Notify::new()),
        }
    }

    fn envelope(id: u64, event: DomainEvent) -> EventEnvelope {
        EventEnvelope {
            id,
            event: Arc::new(event),
        }
    }

    #[tokio::test(start_paused = true)]
    async fn invalidations_are_coalesced_per_window() {
        use arka_domain::shared::VersionId;
        use arka_infrastructure::events::EventBus;

        let bus = EventBus::new(16);
        let emitter = Arc::new(RecordingEmitter::new());
        let cancel = CancellationToken::new();
        let task = spawn_domain_bridge_with_window(
            bus.subscribe(),
            bridge_targets(emitter.clone()),
            cancel.clone(),
            Duration::from_millis(100),
        );
        let at = Timestamp::now();

        // Two events inside one window → one event with the union, exact duplicates removed.
        let server = ServerId::new();
        let plan = arka_domain::shared::PlanId::new();
        bus.publish(envelope(
            1,
            DomainEvent::ServerRemoved {
                server_id: server,
                occurred_at: at,
            },
        ));
        bus.publish(envelope(
            2,
            DomainEvent::VersionPinned {
                version_id: VersionId::new(),
                plan_id: plan,
                occurred_at: at,
            },
        ));
        tokio::task::yield_now().await;
        assert_eq!(
            emitter.count(READMODEL_INVALIDATED),
            0,
            "still in the window"
        );
        tokio::time::sleep(Duration::from_millis(99)).await;
        assert_eq!(emitter.count(READMODEL_INVALIDATED), 0);
        tokio::time::sleep(Duration::from_millis(2)).await;
        tokio::task::yield_now().await;
        assert_eq!(
            emitter.count(READMODEL_INVALIDATED),
            1,
            "one coalesced event"
        );
        let events = emitter.events();
        let UiEvent::ReadModelInvalidated(invalidated) = &events[0] else {
            panic!("expected the invalidation");
        };
        for key in ["schematic", "servers", "versions", "activity"] {
            assert!(
                invalidated.keys.contains(&vec![key.to_owned()]),
                "{key}: {:?}",
                invalidated.keys
            );
        }
        assert!(
            invalidated
                .keys
                .contains(&vec!["plan".to_owned(), plan.to_string()])
        );
        let mut unique = invalidated.keys.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(invalidated.keys, unique);

        // A second, disjoint window is a second event.
        bus.publish(envelope(
            3,
            DomainEvent::ServerRemoved {
                server_id: server,
                occurred_at: at,
            },
        ));
        tokio::time::sleep(Duration::from_millis(100)).await;
        tokio::task::yield_now().await;
        assert_eq!(emitter.count(READMODEL_INVALIDATED), 2);

        cancel.cancel();
        task.await.unwrap();
    }
}
