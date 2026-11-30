//! [`CompactionRuntime`]: runs the compactions of the deduplicated repositories in the
//! background (SDD §10.16).
//!
//! - **Requests** come through [`CompactionHandle`]: after a retention (only if the
//!   repository says it is due), from the maximum space and from "Compactar ahora".
//! - **One at a time** (its own permit) and one per destination, with the power assertion.
//!   The destination itself is taken inside the compaction (`DestinationLocks`, shared with
//!   the synchronizer, the transfers and the incremental writes).
//! - A compaction that gave its destination up to a run (or was cut) is asked for again a
//!   little later: it is idempotent and goes on where it was.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::ports::PowerGuard;
use arka_application::storage::RepositoryCompactor;
use arka_application::storage::ports::{CompactionReason, CompactionTrigger};
use arka_domain::shared::DestinationId;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// A compaction that stopped before the end is retried after this.
pub const COMPACTION_RETRY: Duration = Duration::from_secs(10 * 60);

type Request = (DestinationId, CompactionReason);

/// The [`CompactionTrigger`] of the handlers and the pipelines: a channel to the runtime.
#[derive(Debug, Clone)]
pub struct CompactionHandle {
    tx: mpsc::UnboundedSender<Request>,
}

impl CompactionHandle {
    /// The handle and the receiver the [`CompactionRuntime`] consumes.
    #[must_use]
    pub fn channel() -> (Self, mpsc::UnboundedReceiver<Request>) {
        let (tx, rx) = mpsc::unbounded_channel();
        (Self { tx }, rx)
    }
}

impl CompactionTrigger for CompactionHandle {
    fn compact(&self, destination: DestinationId, reason: CompactionReason) {
        if self.tx.send((destination, reason)).is_err() {
            tracing::debug!(%destination, "compaction runtime not running: request dropped");
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// See the module docs.
pub struct CompactionRuntime {
    compactor: Arc<RepositoryCompactor>,
    power: Arc<dyn PowerGuard>,
    permits: Arc<Semaphore>,
    running: Mutex<HashSet<DestinationId>>,
    /// To ask again for an interrupted compaction.
    again: CompactionHandle,
    retry: Duration,
}

impl CompactionRuntime {
    #[must_use]
    pub fn new(
        compactor: Arc<RepositoryCompactor>,
        power: Arc<dyn PowerGuard>,
        again: CompactionHandle,
    ) -> Self {
        Self {
            compactor,
            power,
            permits: Arc::new(Semaphore::new(1)),
            running: Mutex::new(HashSet::new()),
            again,
            retry: COMPACTION_RETRY,
        }
    }

    /// Another delay before retrying an interrupted compaction (tests).
    #[must_use]
    pub const fn with_retry(mut self, retry: Duration) -> Self {
        self.retry = retry;
        self
    }

    /// Runs until `shutdown`.
    pub async fn run(
        self: Arc<Self>,
        mut requests: mpsc::UnboundedReceiver<Request>,
        shutdown: CancellationToken,
    ) {
        let mut tasks = JoinSet::new();
        loop {
            tokio::select! {
                () = shutdown.cancelled() => break,
                request = requests.recv() => {
                    let Some((id, reason)) = request else { break };
                    if !lock(&self.running).insert(id) {
                        continue; // Already compacting it: that pass covers this request.
                    }
                    let me = self.clone();
                    let cancel = shutdown.child_token();
                    tasks.spawn(async move {
                        me.one(id, reason, &cancel).await;
                        lock(&me.running).remove(&id);
                    });
                }
                Some(_) = tasks.join_next(), if !tasks.is_empty() => {}
            }
        }
        shutdown.cancel();
        while tasks.join_next().await.is_some() {}
    }

    /// One request: evaluated, then run holding a permit and the power assertion.
    pub async fn one(
        &self,
        id: DestinationId,
        reason: CompactionReason,
        cancel: &CancellationToken,
    ) {
        if !reason.is_forced() && !self.compactor.due(id).await {
            return;
        }
        let Ok(_permit) = self.permits.clone().acquire_owned().await else {
            return;
        };
        let _power = self.power.hold("Arka: compactando copias incrementales");
        match self.compactor.compact(id, cancel).await {
            Ok(Some(outcome)) if outcome.interrupted && !cancel.is_cancelled() => {
                let (again, retry) = (self.again.clone(), self.retry);
                tokio::spawn(async move {
                    tokio::time::sleep(retry).await;
                    again.compact(id, CompactionReason::Manual);
                });
            }
            Ok(_) => {}
            Err(e) => tracing::warn!(destination = %id, error = %e, "compaction failed"),
        }
    }
}
