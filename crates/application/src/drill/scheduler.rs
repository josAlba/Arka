//! When the scheduled drills run (SDD §10.11): every task whose cadence is due (30 days by
//! default) gets a drill of its latest available version, inside the quiet hours of the
//! verification (01:00–06:00 by default), one at a time. The infrastructure calls
//! [`DrillScheduler::tick`] every minute with the local time of this computer.

use std::sync::Arc;

use arka_domain::drill::{DrillTrigger, LastDrill, is_due};
use arka_domain::shared::{DrillId, PlanId, VersionId};
use arka_time::CivilDateTime;
use arka_time::{SignedDuration, Timestamp};

use super::ports::{DrillJob, DrillRepository, DrillRunner, DrillStore};
use super::progress::DrillProgress;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, SettingsRepository, VersionRepository};

/// What the scheduler needs.
#[derive(Clone)]
pub struct DrillSchedulerDeps {
    pub plans: Arc<dyn PlanRepository>,
    pub versions: Arc<dyn VersionRepository>,
    pub settings: Arc<dyn SettingsRepository>,
    pub store: Arc<dyn DrillStore>,
    pub repository: Arc<dyn DrillRepository>,
    pub progress: Arc<DrillProgress>,
    pub runner: Arc<dyn DrillRunner>,
    pub clock: Arc<dyn Clock>,
}

/// See the module docs.
pub struct DrillScheduler {
    d: DrillSchedulerDeps,
}

/// Queues a drill (shared by "Probar restauración" and the scheduler): the drill already
/// queued or running for the version keeps its id.
///
/// # Errors
/// The runner refused it (Arka is closing).
pub fn enqueue(
    progress: &DrillProgress,
    runner: &dyn DrillRunner,
    version: VersionId,
    plan: PlanId,
    trigger: DrillTrigger,
) -> Result<DrillId, AppError> {
    if let Some(existing) = progress.for_version(version) {
        return Ok(existing);
    }
    let job = DrillJob {
        id: DrillId::new(),
        version,
        trigger,
    };
    progress.queued(job, Some(plan));
    if let Err(e) = runner.submit(job) {
        progress.finished(job.id);
        return Err(e);
    }
    Ok(job.id)
}

impl DrillScheduler {
    #[must_use]
    pub const fn new(deps: DrillSchedulerDeps) -> Self {
        Self { d: deps }
    }

    /// The tasks whose scheduled drill is due at `now`, with their latest available version
    /// (oldest drill first).
    ///
    /// # Errors
    /// A repository failed.
    pub async fn due(&self, now: Timestamp) -> Result<Vec<(PlanId, VersionId)>, AppError> {
        let settings = self.d.store.settings().await?;
        let own = self.d.store.plans().await?;
        let last = self.d.repository.last_by_plan().await?;
        let mut due: Vec<(Option<Timestamp>, PlanId, VersionId)> = Vec::new();
        for plan in self.d.plans.list().await? {
            if plan.is_deleted() {
                continue;
            }
            let cadence = own
                .get(&plan.id())
                .copied()
                .unwrap_or_default()
                .cadence
                .resolve(settings.cadence());
            let previous = last.get(&plan.id()).copied();
            if !is_due(cadence, previous, now) {
                continue;
            }
            let latest = self
                .d
                .versions
                .list_by_plan(plan.id())
                .await?
                .into_iter()
                .filter(|v| v.status().is_available())
                .max_by_key(arka_domain::catalog::BackupVersion::created_at);
            if let Some(version) = latest {
                due.push((previous.map(|l| l.at), plan.id(), version.id()));
            }
        }
        due.sort_by_key(|(at, _, _)| *at);
        Ok(due.into_iter().map(|(_, p, v)| (p, v)).collect())
    }

    /// One pass: inside the quiet hours (`local` is the time of this computer) and with no
    /// scheduled drill queued, queues the most overdue one. Returns it.
    ///
    /// # Errors
    /// A repository failed.
    pub async fn tick(&self, local: CivilDateTime) -> Result<Option<DrillId>, AppError> {
        let window = self.d.settings.get().await?.verification;
        if !window.in_window(&local) {
            return Ok(None);
        }
        let busy = self
            .d
            .progress
            .status()
            .drills
            .iter()
            .any(|d| d.trigger == DrillTrigger::Scheduled.as_str());
        if busy {
            return Ok(None);
        }
        let now = self.d.clock.now();
        let Some((plan, version)) = self
            .due(now)
            .await?
            .into_iter()
            .find(|(p, _)| !self.d.progress.has_plan(*p))
        else {
            return Ok(None);
        };
        let id = enqueue(
            &self.d.progress,
            &*self.d.runner,
            version,
            plan,
            DrillTrigger::Scheduled,
        )?;
        tracing::info!(drill = %id, plan = %plan, version = %version, "scheduled drill queued");
        Ok(Some(id))
    }
}

/// When the next scheduled drill of a task is due (`None`: off).
#[must_use]
pub fn next_due(
    cadence: arka_domain::drill::DrillCadence,
    last: Option<LastDrill>,
    now: Timestamp,
) -> Option<Timestamp> {
    let days = cadence.days()?;
    Some(last.map_or(now, |l| {
        let wait = if l.skipped {
            SignedDuration::from_hours(arka_domain::drill::schedule::SKIPPED_RETRY_HOURS)
                .min(SignedDuration::from_hours(24 * (i64::from(days))))
        } else {
            SignedDuration::from_hours(24 * (i64::from(days)))
        };
        (l.at + wait).max(now)
    }))
}
