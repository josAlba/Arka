//! The drills on tokio (SDD §10.11): every drill is a task that waits for the single slot
//! of the drills (a semaphore of 1, separate from the backups'), and a loop that asks the
//! [`DrillScheduler`] every minute whether a scheduled drill is due, with the local time of
//! this computer. At start-up it first purges what an interrupted drill left.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::AppError;
use arka_application::drill::pipeline::DrillPipeline;
use arka_application::drill::ports::{DrillJob, DrillRunner};
use arka_application::drill::scheduler::DrillScheduler;
use arka_domain::shared::DrillId;
use arka_time::CivilDateTime;
use arka_time::Timestamp;
use tokio::sync::Semaphore;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use tokio_util::task::TaskTracker;

/// Drills at the same time.
pub const DRILL_SLOTS: usize = 1;
/// How often the scheduler looks.
pub const DRILL_TICK: Duration = Duration::from_secs(60);

/// The local time of an instant (the quiet hours are in the time zone of this computer).
pub type LocalTime = Arc<dyn Fn(Timestamp) -> CivilDateTime + Send + Sync>;

#[derive(Clone)]
pub struct TokioDrillRuntime {
    pipeline: Arc<DrillPipeline>,
    slots: Arc<Semaphore>,
    tokens: Arc<Mutex<HashMap<DrillId, CancellationToken>>>,
    tracker: TaskTracker,
    /// Stops everything at shutdown.
    shutdown: CancellationToken,
}

impl std::fmt::Debug for TokioDrillRuntime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokioDrillRuntime")
            .field("drills", &self.active().len())
            .finish_non_exhaustive()
    }
}

impl TokioDrillRuntime {
    #[must_use]
    pub fn new(pipeline: Arc<DrillPipeline>) -> Self {
        Self {
            pipeline,
            slots: Arc::new(Semaphore::new(DRILL_SLOTS)),
            tokens: Arc::default(),
            tracker: TaskTracker::new(),
            shutdown: CancellationToken::new(),
        }
    }

    #[must_use]
    pub fn pipeline(&self) -> &Arc<DrillPipeline> {
        &self.pipeline
    }

    /// Drills queued or running.
    #[must_use]
    pub fn active(&self) -> Vec<DrillId> {
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .copied()
            .collect()
    }

    /// Cancels every drill and waits (at most `grace`) for them to clean up.
    pub async fn shutdown(&self, grace: Duration) {
        self.shutdown.cancel();
        self.tracker.close();
        if tokio::time::timeout(grace, self.tracker.wait())
            .await
            .is_err()
        {
            tracing::warn!("drills still cleaning up at shutdown");
        }
    }

    /// Purges the leftovers of interrupted drills, then asks the scheduler every `tick`
    /// (until `cancel`).
    pub fn spawn_scheduler(
        &self,
        scheduler: Arc<DrillScheduler>,
        local: LocalTime,
        clock: Arc<dyn arka_application::ports::Clock>,
        tick: Duration,
        cancel: CancellationToken,
    ) -> JoinHandle<()> {
        let pipeline = self.pipeline.clone();
        tokio::spawn(async move {
            pipeline.purge_leftovers().await;
            let mut ticker = tokio::time::interval(tick);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    _ = ticker.tick() => {}
                }
                let now = local(clock.now());
                if let Err(e) = scheduler.tick(now).await {
                    tracing::warn!(error = %e, "drill scheduler pass failed");
                }
            }
        })
    }
}

impl DrillRunner for TokioDrillRuntime {
    fn submit(&self, job: DrillJob) -> Result<(), AppError> {
        if self.shutdown.is_cancelled() {
            return Err(AppError::Unavailable("Arka is closing".into()));
        }
        let handle = tokio::runtime::Handle::try_current()
            .map_err(|e| AppError::Internal(format!("no runtime: {e}")))?;
        let token = self.shutdown.child_token();
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(job.id, token.clone());
        let this = self.clone();
        let task = async move {
            let permit = tokio::select! {
                permit = this.slots.clone().acquire_owned() => permit.ok(),
                () = token.cancelled() => None,
            };
            if permit.is_some() && !token.is_cancelled() {
                // A panic of the drill must not leave it "running".
                let pipeline = this.pipeline.clone();
                let run_token = token.clone();
                let outcome = tokio::spawn(async move { pipeline.run(job, run_token).await }).await;
                match outcome {
                    Ok(Ok(_)) => {}
                    Ok(Err(e)) => tracing::warn!(drill = %job.id, error = %e, "drill not recorded"),
                    Err(e) => tracing::error!(drill = %job.id, error = %e, "drill panicked"),
                }
            }
            drop(permit);
            this.pipeline.progress().finished(job.id);
            this.tokens
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&job.id);
        };
        handle.spawn(self.tracker.track_future(task));
        Ok(())
    }

    fn cancel(&self, drill: DrillId) -> bool {
        self.tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&drill)
            .map(CancellationToken::cancel)
            .is_some()
    }
}
