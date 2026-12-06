//! [`SyncRuntime`]: drives the copy synchronizer (SDD §10.6).
//!
//! - **Triggers**: [`SyncHandle::deliver_now`] ("Entregar ahora", a volume mounted, a remote
//!   destination that answers again) and a periodic pass over the destinations with pending
//!   copies, with a back-off per destination from 1 min to 1 h while they stay unavailable.
//! - **Concurrency**: its own semaphore — 2 deliveries at a time and 1 per destination —
//!   independent of the runs (`RunExecutor`), and the power assertion while it delivers.
//! - Nothing it does changes the result of a run.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::ports::{Clock, PowerGuard};
use arka_application::storage::ports::SyncTrigger;
use arka_application::storage::{CopySynchronizer, SyncReport};
use arka_domain::shared::DestinationId;
use arka_time::{SignedDuration, Timestamp};
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// Deliveries at a time (SDD §10.6).
pub const MAX_PARALLEL: usize = 2;
/// The periodic pass.
pub const TICK: Duration = Duration::from_secs(60);
const BACKOFF_MIN: SignedDuration = SignedDuration::from_mins(1);
const BACKOFF_MAX: SignedDuration = SignedDuration::from_hours(1);

/// The [`SyncTrigger`] the handlers use: a channel to the runtime (created before it, so the
/// `StorageContext` can hold it).
#[derive(Debug, Clone)]
pub struct SyncHandle {
    tx: mpsc::UnboundedSender<Option<DestinationId>>,
}

impl SyncHandle {
    /// The handle and the receiver the [`SyncRuntime`] consumes.
    #[must_use]
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<Option<DestinationId>>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }
}

impl SyncTrigger for SyncHandle {
    fn deliver_now(&self, destination: Option<DestinationId>) {
        if self.tx.send(destination).is_err() {
            tracing::debug!("synchronizer not running: delivery request dropped");
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One writer per destination at a time (SDD §10.6, §6.11.2), shared by the synchronizer and
/// the transfers: a delivery skips a destination that is busy (the periodic pass retries
/// it); a transfer waits until both of its destinations are free and holds them until it
/// ends.
#[derive(Debug, Default)]
pub struct DestinationLocks {
    busy: Mutex<HashSet<DestinationId>>,
    released: tokio::sync::Notify,
}

impl DestinationLocks {
    /// Takes every destination of `ids`, or none.
    pub fn try_acquire(&self, ids: &[DestinationId]) -> bool {
        let mut busy = lock(&self.busy);
        if ids.iter().any(|id| busy.contains(id)) {
            return false;
        }
        busy.extend(ids.iter().copied());
        true
    }

    /// Waits until every destination of `ids` is free and takes them; `false` if `cancel`
    /// fired first.
    pub async fn acquire(&self, ids: &[DestinationId], cancel: &CancellationToken) -> bool {
        loop {
            if self.try_acquire(ids) {
                return true;
            }
            tokio::select! {
                () = cancel.cancelled() => return false,
                () = self.released.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }

    pub fn release(&self, ids: &[DestinationId]) {
        let mut busy = lock(&self.busy);
        for id in ids {
            busy.remove(id);
        }
        drop(busy);
        self.released.notify_waiters();
    }

    #[must_use]
    pub fn is_busy(&self, id: DestinationId) -> bool {
        lock(&self.busy).contains(&id)
    }

    /// [`Self::try_acquire`] as a [`DestinationLease`]: the destinations are released when it
    /// is dropped, also when the future holding it is abandoned or panics.
    #[must_use]
    pub fn try_lease(self: &Arc<Self>, ids: &[DestinationId]) -> Option<DestinationLease> {
        self.try_acquire(ids).then(|| DestinationLease {
            locks: self.clone(),
            ids: ids.to_vec(),
        })
    }

    /// [`Self::acquire`] as a [`DestinationLease`]; `None` if `cancel` fired first. The lease
    /// is armed as soon as the destinations are taken, so dropping the future right after
    /// never leaves them taken.
    pub async fn lease(
        self: &Arc<Self>,
        ids: &[DestinationId],
        cancel: &CancellationToken,
    ) -> Option<DestinationLease> {
        loop {
            if let Some(lease) = self.try_lease(ids) {
                return Some(lease);
            }
            tokio::select! {
                () = cancel.cancelled() => return None,
                () = self.released.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
        }
    }
}

/// Destinations taken in [`DestinationLocks`], released on drop (RAII).
#[derive(Debug)]
#[must_use = "the destinations are released as soon as the lease is dropped"]
pub struct DestinationLease {
    locks: Arc<DestinationLocks>,
    ids: Vec<DestinationId>,
}

impl DestinationLease {
    /// The destinations it holds.
    #[must_use]
    pub fn ids(&self) -> &[DestinationId] {
        &self.ids
    }
}

impl Drop for DestinationLease {
    fn drop(&mut self) {
        self.locks.release(&self.ids);
    }
}

/// Retry schedule of a destination that is not reachable.
#[derive(Debug, Clone, Copy)]
struct Backoff {
    failures: u32,
    next_at: Timestamp,
}

/// See the module docs.
pub struct SyncRuntime {
    synchronizer: Arc<CopySynchronizer>,
    power: Arc<dyn PowerGuard>,
    clock: Arc<dyn Clock>,
    permits: Arc<Semaphore>,
    /// One delivery (or transfer) per destination at a time.
    locks: Arc<DestinationLocks>,
    backoff: Mutex<HashMap<DestinationId, Backoff>>,
    tick: Duration,
}

impl SyncRuntime {
    #[must_use]
    pub fn new(
        synchronizer: Arc<CopySynchronizer>,
        power: Arc<dyn PowerGuard>,
        clock: Arc<dyn Clock>,
    ) -> Self {
        Self {
            synchronizer,
            power,
            clock,
            permits: Arc::new(Semaphore::new(MAX_PARALLEL)),
            locks: Arc::new(DestinationLocks::default()),
            backoff: Mutex::new(HashMap::new()),
            tick: TICK,
        }
    }

    /// Shares the locks of the destinations with the transfers (SDD §6.11.2).
    #[must_use]
    pub fn with_locks(mut self, locks: Arc<DestinationLocks>) -> Self {
        self.locks = locks;
        self
    }

    /// A faster periodic pass (tests).
    #[must_use]
    pub const fn with_tick(mut self, tick: Duration) -> Self {
        self.tick = tick;
        self
    }

    /// Runs until `shutdown`: requests from the handle and the periodic pass.
    pub async fn run(
        self: Arc<Self>,
        mut requests: mpsc::UnboundedReceiver<Option<DestinationId>>,
        shutdown: CancellationToken,
    ) {
        let mut tasks = JoinSet::new();
        let mut interval = tokio::time::interval(self.tick);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                request = requests.recv() => {
                    let Some(request) = request else { break };
                    // An explicit request skips the back-off.
                    match request {
                        Some(id) => {
                            lock(&self.backoff).remove(&id);
                            self.spawn(&mut tasks, id, &shutdown);
                        }
                        None => self.pass(&mut tasks, &shutdown, true).await,
                    }
                }
                _ = interval.tick() => self.pass(&mut tasks, &shutdown, false).await,
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
        shutdown.cancel();
        while tasks.join_next().await.is_some() {}
    }

    /// Every destination with pending copies whose back-off is due (or all with `force`).
    async fn pass(
        self: &Arc<Self>,
        tasks: &mut JoinSet<()>,
        shutdown: &CancellationToken,
        force: bool,
    ) {
        let destinations = match self.synchronizer.pending_destinations().await {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(error = %e, "synchronizer: pending copies not read");
                return;
            }
        };
        let now = self.clock.now();
        for id in destinations {
            let due = force
                || lock(&self.backoff)
                    .get(&id)
                    .is_none_or(|b| b.next_at <= now);
            if due {
                self.spawn(tasks, id, shutdown);
            }
        }
    }

    fn spawn(
        self: &Arc<Self>,
        tasks: &mut JoinSet<()>,
        id: DestinationId,
        shutdown: &CancellationToken,
    ) {
        let Some(lease) = self.locks.try_lease(&[id]) else {
            return; // Already delivering to it, or a transfer holds it.
        };
        let me = self.clone();
        let cancel = shutdown.child_token();
        tasks.spawn(async move {
            let report = me.deliver(id, &cancel).await;
            drop(lease);
            me.after(id, report.as_ref());
        });
    }

    /// One pass over one destination, holding a permit and the power assertion.
    pub async fn deliver(
        &self,
        id: DestinationId,
        cancel: &CancellationToken,
    ) -> Option<SyncReport> {
        let Ok(_permit) = self.permits.clone().acquire_owned().await else {
            return None;
        };
        let _power = self.power.hold("Arka: entregando copias pendientes");
        match self.synchronizer.deliver(id, cancel).await {
            Ok(report) => Some(report),
            Err(e) => {
                tracing::warn!(destination = %id, error = %e, "synchronizer pass failed");
                None
            }
        }
    }

    fn after(&self, id: DestinationId, report: Option<&SyncReport>) {
        let retry = report.is_none_or(|r| r.unavailable || r.still_pending > 0);
        let mut backoff = lock(&self.backoff);
        if retry {
            let failures = backoff.get(&id).map_or(0, |b| b.failures) + 1;
            let delay = BACKOFF_MIN
                .checked_mul(1 << failures.saturating_sub(1).min(6))
                .unwrap_or(BACKOFF_MAX)
                .min(BACKOFF_MAX);
            backoff.insert(
                id,
                Backoff {
                    failures,
                    next_at: self.clock.now() + delay,
                },
            );
        } else {
            backoff.remove(&id);
        }
    }

    /// When the next automatic retry of `id` is due (tests and diagnostics).
    #[must_use]
    pub fn next_retry(&self, id: DestinationId) -> Option<Timestamp> {
        lock(&self.backoff).get(&id).map(|b| b.next_at)
    }
}
