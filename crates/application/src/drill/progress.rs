//! The drills queued and running, in memory (`GetDrillStatus`): the Registro shows
//! "Probando restauración…" on the version, with its phase.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arka_domain::shared::{DrillId, PlanId, VersionId};
use chrono::{DateTime, Utc};

use super::dto::{ActiveDrillDto, DrillStatusDto};
use super::ports::DrillJob;
use crate::dto::timestamp;

/// Where a drill is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrillPhase {
    Queued,
    /// A copy writes to the destination of the version: the drill waits (never at the same
    /// time).
    Waiting,
    Fetching,
    Restoring,
    Checking,
    Cleanup,
}

impl DrillPhase {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Waiting => "waiting",
            Self::Fetching => "fetching",
            Self::Restoring => "restoring",
            Self::Checking => "checking",
            Self::Cleanup => "cleanup",
        }
    }
}

#[derive(Debug, Clone)]
struct Entry {
    job: DrillJob,
    plan: Option<PlanId>,
    phase: DrillPhase,
    done: u64,
    total: Option<u64>,
    started_at: Option<DateTime<Utc>>,
}

/// See the module docs.
#[derive(Default)]
pub struct DrillProgress {
    entries: Mutex<Vec<Entry>>,
    on_change: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl std::fmt::Debug for DrillProgress {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DrillProgress")
            .field("drills", &lock(&self.entries).len())
            .finish_non_exhaustive()
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl DrillProgress {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Called when a drill is queued, changes phase or ends (the UI refetches).
    pub fn set_observer(&self, observer: Arc<dyn Fn() + Send + Sync>) {
        *lock(&self.on_change) = Some(observer);
    }

    fn changed(&self) {
        let observer = lock(&self.on_change).clone();
        if let Some(observer) = observer {
            observer();
        }
    }

    /// The drill queued or running for `version`, if any.
    #[must_use]
    pub fn for_version(&self, version: VersionId) -> Option<DrillId> {
        lock(&self.entries)
            .iter()
            .find(|e| e.job.version == version)
            .map(|e| e.job.id)
    }

    /// Whether a drill of `plan` is queued or running.
    #[must_use]
    pub fn has_plan(&self, plan: PlanId) -> bool {
        lock(&self.entries).iter().any(|e| e.plan == Some(plan))
    }

    #[must_use]
    pub fn contains(&self, drill: DrillId) -> bool {
        lock(&self.entries).iter().any(|e| e.job.id == drill)
    }

    pub fn queued(&self, job: DrillJob, plan: Option<PlanId>) {
        lock(&self.entries).push(Entry {
            job,
            plan,
            phase: DrillPhase::Queued,
            done: 0,
            total: None,
            started_at: None,
        });
        self.changed();
    }

    pub fn started(&self, drill: DrillId, at: DateTime<Utc>) {
        self.update(drill, |e| e.started_at = Some(at));
    }

    pub fn phase(&self, drill: DrillId, phase: DrillPhase, total: Option<u64>) {
        self.update(drill, |e| {
            e.phase = phase;
            e.done = 0;
            e.total = total;
        });
    }

    /// Progress within the phase (no notification: it is polled).
    pub fn advance(&self, drill: DrillId, done: u64) {
        if let Some(e) = lock(&self.entries).iter_mut().find(|e| e.job.id == drill) {
            e.done = done;
        }
    }

    pub fn finished(&self, drill: DrillId) {
        lock(&self.entries).retain(|e| e.job.id != drill);
        self.changed();
    }

    fn update(&self, drill: DrillId, f: impl FnOnce(&mut Entry)) {
        let found = {
            let mut entries = lock(&self.entries);
            entries
                .iter_mut()
                .find(|e| e.job.id == drill)
                .map(f)
                .is_some()
        };
        if found {
            self.changed();
        }
    }

    /// `GetDrillStatus`.
    #[must_use]
    pub fn status(&self) -> DrillStatusDto {
        DrillStatusDto {
            drills: lock(&self.entries)
                .iter()
                .map(|e| ActiveDrillDto {
                    drill_id: e.job.id.to_string(),
                    version_id: e.job.version.to_string(),
                    plan_id: e.plan.map(|p| p.to_string()).unwrap_or_default(),
                    trigger: e.job.trigger.as_str().to_owned(),
                    phase: e.phase.as_str().to_owned(),
                    done: e.done,
                    total: e.total,
                    started_at: e.started_at.map(timestamp),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use arka_domain::drill::DrillTrigger;

    use super::*;

    #[test]
    fn tracks_queue_phases_and_end() {
        let progress = DrillProgress::new();
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        progress.set_observer(Arc::new(move || {
            c.fetch_add(1, Ordering::SeqCst);
        }));
        let job = DrillJob {
            id: DrillId::new(),
            version: VersionId::new(),
            trigger: DrillTrigger::Manual,
        };
        let plan = PlanId::new();
        progress.queued(job, Some(plan));
        assert_eq!(progress.for_version(job.version), Some(job.id));
        assert!(progress.has_plan(plan));
        progress.phase(job.id, DrillPhase::Restoring, Some(10));
        progress.advance(job.id, 4);
        let status = progress.status();
        assert_eq!(status.drills[0].phase, "restoring");
        assert_eq!(status.drills[0].done, 4);
        progress.finished(job.id);
        assert!(progress.status().drills.is_empty());
        assert!(!progress.contains(job.id));
        assert_eq!(calls.load(Ordering::SeqCst), 3);
    }
}
