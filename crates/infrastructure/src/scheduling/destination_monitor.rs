//! [`DestinationMonitor`]: what the volumes and the remote destinations do (SDD §6.3.1, §6.11,
//! §10.6).
//!
//! - A volume is **mounted**: its destinations become `Connected` and the synchronizer is
//!   asked to deliver their pending copies; after a settle delay (10 s) the plans «Al
//!   conectarlo» whose source lives on it run, if `min_interval` passed since their last good
//!   copy. When such a run succeeds, a notification says the volume can be ejected.
//! - A volume is **unmounted**: its destinations become `Disconnected`.
//! - Every few minutes the remote destinations (SFTP, FTP) are checked: one that answers
//!   again is `Connected` (and delivers), one that does not is `Disconnected`, one that
//!   rejects the credentials is `Unavailable`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::bus::CommandBus;
use arka_application::commands::RunPlanNow;
use arka_application::ops::ports::{
    Notification, NotificationKind, NotificationLevel, NotificationTarget, Notifier,
};
use arka_application::ports::{
    Clock, PlanRepository, RunRepository, StoreError, VersionRepository,
};
use arka_application::storage::commands::{DestinationObservation, ObserveDestination};
use arka_application::storage::ports::{
    DestinationRepository, DestinationStores, SyncTrigger, VolumeEvent, VolumeWatcher,
};
use arka_domain::execution::RunState;
use arka_domain::shared::{DestinationId, PlanId, RunId};
use arka_domain::storage::{Destination, VolumeUuid};
use arka_domain::tasks::{BackupPlan, Schedule};
use arka_time::Timestamp;
use futures::StreamExt;
use tokio_util::sync::CancellationToken;

/// Wait after a mount before firing «Al conectarlo» (the OS finishes mounting).
pub const SETTLE: Duration = Duration::from_secs(10);
/// Check of the remote destinations.
pub const REMOTE_EVERY: Duration = Duration::from_secs(5 * 60);
/// How often a «Al conectarlo» run is polled until it ends.
const RUN_POLL: Duration = Duration::from_secs(2);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the monitor needs.
#[derive(Clone)]
pub struct DestinationMonitorDeps {
    pub bus: Arc<CommandBus>,
    pub destinations: Arc<dyn DestinationRepository>,
    pub stores: Arc<dyn DestinationStores>,
    pub volumes: Arc<dyn VolumeWatcher>,
    pub plans: Arc<dyn PlanRepository>,
    pub versions: Arc<dyn VersionRepository>,
    pub runs: Arc<dyn RunRepository>,
    pub sync: Arc<dyn SyncTrigger>,
    /// «Ya puedes expulsarlo».
    pub notifier: Option<Arc<dyn Notifier>>,
    pub clock: Arc<dyn Clock>,
}

/// See the module docs.
pub struct DestinationMonitor {
    d: DestinationMonitorDeps,
    settle: Duration,
    remote_every: Duration,
    /// Last «Al conectarlo» fire of each plan (a second mount within `min_interval` while
    /// the first copy runs does not fire again).
    fired: Mutex<HashMap<PlanId, Timestamp>>,
}

impl DestinationMonitor {
    #[must_use]
    pub fn new(deps: DestinationMonitorDeps) -> Self {
        Self {
            d: deps,
            settle: SETTLE,
            remote_every: REMOTE_EVERY,
            fired: Mutex::new(HashMap::new()),
        }
    }

    /// Shorter delays (tests).
    #[must_use]
    pub const fn with_timing(mut self, settle: Duration, remote_every: Duration) -> Self {
        self.settle = settle;
        self.remote_every = remote_every;
        self
    }

    /// Reconciles the stored status with the mounted volumes, then follows the events until
    /// `shutdown`.
    pub async fn run(self: Arc<Self>, shutdown: CancellationToken) {
        let mut events = self.d.volumes.subscribe();
        self.reconcile().await;
        let mut remote = tokio::time::interval(self.remote_every);
        remote.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                event = events.next() => match event {
                    Some(VolumeEvent::Mounted(info)) => {
                        self.volume_changed(&info.uuid, true).await;
                        let me = self.clone();
                        let stop = shutdown.clone();
                        tokio::spawn(async move {
                            tokio::select! {
                                () = stop.cancelled() => {}
                                () = tokio::time::sleep(me.settle) => {
                                    me.fire_when_connected(&info.uuid, &stop).await;
                                }
                            }
                        });
                    }
                    Some(VolumeEvent::Unmounted { uuid }) => self.volume_changed(&uuid, false).await,
                    None => break,
                },
                _ = remote.tick() => {
                    // A volume that never unmounted gets no event: reconcile it here so a
                    // destination stuck in `Unavailable` (a failed probe or write) recovers
                    // once it is mounted again.
                    self.reconcile().await;
                    self.check_remotes().await;
                }
            }
        }
    }

    /// The status of every volume destination as the watcher sees it now.
    pub async fn reconcile(&self) {
        let Ok(destinations) = self.d.destinations.list().await else {
            return;
        };
        let mounted = self.d.volumes.mounted();
        for d in destinations.into_iter().filter(Destination::is_enabled) {
            if let Some(volume) = d.location().volume() {
                let here = mounted.iter().any(|v| v.uuid == *volume);
                self.observe(
                    d.id(),
                    if here {
                        DestinationObservation::Connected
                    } else {
                        DestinationObservation::Disconnected
                    },
                    Deliver::IfChanged,
                )
                .await;
            }
        }
    }

    /// Records what was observed. A destination that comes back asks for a delivery; a
    /// periodic check that finds it as it was does not (the synchronizer keeps its own retries
    /// and backoff, SDD §10.6).
    async fn observe(
        &self,
        id: DestinationId,
        observation: DestinationObservation,
        deliver: Deliver,
    ) -> bool {
        let connected = observation == DestinationObservation::Connected;
        match self
            .d
            .bus
            .dispatch(ObserveDestination {
                destination: id,
                observation,
            })
            .await
        {
            Ok(changed) => {
                if connected && (changed || deliver == Deliver::Always) {
                    self.d.sync.deliver_now(Some(id));
                }
                // It may hold the only sound copy the others are waiting for (SDD §10.8).
                if connected && changed {
                    self.d.sync.deliver_now(None);
                }
                changed
            }
            Err(e) => {
                tracing::warn!(destination = %id, error = %e, "destination status not recorded");
                false
            }
        }
    }

    /// A volume was mounted or unmounted: its destinations follow.
    ///
    /// It never asks the watcher to read the volumes again: the event already comes from a
    /// fresh read, and a re-read that broadcast again (a volume mounted twice) made a loop
    /// with no pause that filled the disk with logs.
    pub async fn volume_changed(&self, uuid: &VolumeUuid, mounted: bool) {
        let Ok(destinations) = self.d.destinations.list().await else {
            return;
        };
        for d in destinations
            .iter()
            .filter(|d| d.location().volume() == Some(uuid))
        {
            self.d.stores.forget(d.id());
            let observation = if mounted {
                DestinationObservation::Connected
            } else {
                DestinationObservation::Disconnected
            };
            self.observe(d.id(), observation, Deliver::Always).await;
        }
    }

    /// The plans «Al conectarlo» of `uuid` that are due. Returns the runs started.
    pub async fn fire_when_connected(
        self: &Arc<Self>,
        uuid: &VolumeUuid,
        shutdown: &CancellationToken,
    ) -> Vec<RunId> {
        let Ok(plans) = self.d.plans.list().await else {
            return Vec::new();
        };
        let now = self.d.clock.now();
        let mut started = Vec::new();
        for plan in plans.iter().filter(|p| p.is_enabled()) {
            let Schedule::WhenConnected { min_interval } = plan.schedule() else {
                continue;
            };
            if plan.source().volume().map(|v| v.uuid()) != Some(uuid) {
                continue;
            }
            let interval = arka_time::signed_from_std(min_interval.get());
            let last = self.last_copy(plan).await;
            if last.is_some_and(|at| now - at < interval) {
                tracing::info!(plan_id = %plan.id(), "«Al conectarlo»: copied recently, not due");
                continue;
            }
            lock(&self.fired).insert(plan.id(), now);
            match self
                .d
                .bus
                .dispatch(RunPlanNow::scheduled(plan.id(), now))
                .await
            {
                Ok(run) => {
                    tracing::info!(plan_id = %plan.id(), run_id = %run, "«Al conectarlo»: copy started");
                    started.push(run);
                    let me = self.clone();
                    let (plan, stop) = (plan.clone(), shutdown.clone());
                    tokio::spawn(async move { me.notify_when_done(run, &plan, &stop).await });
                }
                Err(e) => {
                    tracing::warn!(plan_id = %plan.id(), error = %e, "«Al conectarlo»: not started")
                }
            }
        }
        started
    }

    /// The last good copy of `plan`, or the last time it was fired here.
    async fn last_copy(&self, plan: &BackupPlan) -> Option<Timestamp> {
        let version = self
            .d
            .versions
            .list_by_plan(plan.id())
            .await
            .ok()
            .and_then(|vs| {
                vs.iter()
                    .filter(|v| !v.status().is_deleted())
                    .map(arka_domain::catalog::BackupVersion::created_at)
                    .max()
            });
        let fired = lock(&self.fired).get(&plan.id()).copied();
        version.max(fired)
    }

    /// «Copia de *Pendrive fotos* terminada · ya puedes expulsarlo».
    async fn notify_when_done(&self, run: RunId, plan: &BackupPlan, shutdown: &CancellationToken) {
        let Some(notifier) = &self.d.notifier else {
            return;
        };
        let state = loop {
            match self.d.runs.get(run).await {
                Ok(Some(r)) if r.state().is_terminal() => break r.state(),
                Ok(Some(_)) => {}
                _ => return,
            }
            tokio::select! {
                () = shutdown.cancelled() => return,
                () = tokio::time::sleep(RUN_POLL) => {}
            }
        };
        if state != RunState::Succeeded {
            return;
        }
        let label = plan
            .source()
            .volume()
            .map_or_else(|| plan.name().as_str().to_owned(), |v| v.label().to_owned());
        let notification = Notification {
            kind: NotificationKind::RunSucceeded,
            level: NotificationLevel::Info,
            title: format!("Copia de {label} terminada · ya puedes expulsarlo"),
            body: plan.name().as_str().to_owned(),
            target: Some(NotificationTarget::EjectSource(plan.id())),
            count: 1,
            occurred_at: self.d.clock.now(),
        };
        if let Err(e) = notifier.notify(&notification).await {
            tracing::warn!(error = %e, "«ya puedes expulsarlo» not shown");
        }
    }

    /// The remote destinations: connected, disconnected or rejecting the credentials.
    pub async fn check_remotes(&self) {
        let Ok(destinations) = self.d.destinations.list().await else {
            return;
        };
        for d in destinations
            .iter()
            .filter(|d| d.kind().is_remote() && d.is_enabled())
        {
            let observation = match self.d.stores.store(d).await {
                Err(e) => observation_of(&e),
                Ok(store) => match store.status().await {
                    Ok(s) if s.mounted => DestinationObservation::Connected,
                    Ok(_) => DestinationObservation::Disconnected,
                    Err(e) => observation_of(&e),
                },
            };
            self.observe(d.id(), observation, Deliver::IfChanged).await;
        }
    }
}

/// When an observation of a connected destination asks the synchronizer for a pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Deliver {
    /// A volume was just mounted: always.
    Always,
    /// A periodic check: only if the destination was not connected before.
    IfChanged,
}

fn observation_of(e: &StoreError) -> DestinationObservation {
    match e {
        StoreError::Denied(_) | StoreError::TooLarge(_) | StoreError::DiskFull(_) => {
            DestinationObservation::Unavailable {
                code: e.code().to_owned(),
                message: e.to_string(),
            }
        }
        _ => DestinationObservation::Disconnected,
    }
}
