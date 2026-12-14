//! `RestoreJob` aggregate (SDD §6.12).

use arka_time::Timestamp;

use super::{
    ItemOutcome, ItemState, RestoreEvent, RestoreItem, RestorePhase, RestoreState, RestoreTarget,
};
use crate::catalog::BackupVersion;
use crate::execution::RunError;
use crate::inventory::Server;
use crate::shared::{
    ByteSize, DomainError, DomainEvent, PlanId, RestoreId, RestoreItemId, RunId, ServerId,
    VersionId,
};

/// Backup of the current state before a restore touches anything (RF-23c).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum SafetyBackup {
    #[default]
    Off,
    /// The plans of the replaced resources are backed up first. `runs` and `versions` are
    /// filled once those backups finish (the versions are pinned: they undo the restore).
    Before {
        runs: Vec<RunId>,
        versions: Vec<VersionId>,
    },
}

impl SafetyBackup {
    #[must_use]
    pub const fn is_on(&self) -> bool {
        matches!(self, Self::Before { .. })
    }

    /// The protected versions (empty while off or not taken yet).
    #[must_use]
    pub fn versions(&self) -> &[VersionId] {
        match self {
            Self::Before { versions, .. } => versions,
            Self::Off => &[],
        }
    }

    #[must_use]
    pub fn runs(&self) -> &[RunId] {
        match self {
            Self::Before { runs, .. } => runs,
            Self::Off => &[],
        }
    }
}

/// Input of one item of [`RestoreJob::queue`]: the facts the invariants need.
#[derive(Debug, Clone)]
pub struct NewRestoreItem<'a> {
    pub id: RestoreItemId,
    pub version: &'a BackupVersion,
    pub target: RestoreTarget,
    /// The server of the target (`None` for a folder of this computer).
    pub target_server: Option<&'a Server>,
    /// The live plan that backs up the target resource, if any.
    pub resource_plan: Option<PlanId>,
}

/// A restore: one or more versions written back (SDD §6.12).
///
/// Invariants (checked by [`Self::queue`]):
/// - at least one item;
/// - only `Available` versions (not `Deleted`, `Missing` or `Corrupt`);
/// - the kind of each version fits its target (database → `Database`; files → a folder);
/// - `ReplaceExisting` needs `confirmed_name == database`;
/// - no two items write to the same database or to overlapping folders;
/// - the access of each server target exists on that server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreJob {
    id: RestoreId,
    items: Vec<RestoreItem>,
    point_in_time: Option<Timestamp>,
    safety_backup: SafetyBackup,
    state: RestoreState,
    cancel_requested: bool,
    created_at: Timestamp,
    started_at: Option<Timestamp>,
    finished_at: Option<Timestamp>,
    events: Vec<DomainEvent>,
}

/// Raw state of a [`RestoreJob`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreJobParts {
    pub id: RestoreId,
    pub items: Vec<RestoreItem>,
    pub point_in_time: Option<Timestamp>,
    pub safety_backup: SafetyBackup,
    pub state: RestoreState,
    pub cancel_requested: bool,
    pub created_at: Timestamp,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
}

impl RestoreJob {
    /// Validates the request (see the type docs) and creates the job `Queued`. The safety
    /// backup is on only if asked for and some item replaces or overwrites a resource that
    /// has a plan. Emits `RestoreQueued`.
    pub fn queue(
        id: RestoreId,
        items: Vec<NewRestoreItem<'_>>,
        point_in_time: Option<Timestamp>,
        safety_backup: bool,
        now: Timestamp,
    ) -> Result<Self, DomainError> {
        if items.is_empty() {
            return Err(DomainError::InvalidValue {
                field: "restore_items",
                reason: "choose at least one thing to restore".to_owned(),
            });
        }
        let mut built: Vec<RestoreItem> = Vec::with_capacity(items.len());
        for new in &items {
            let status = new.version.status();
            if !status.is_available() {
                return Err(DomainError::VersionNotRestorable {
                    status: status.as_str(),
                });
            }
            if !new.target.accepts(new.version.kind()) {
                return Err(DomainError::IncompatibleRestoreTarget {
                    version_kind: new.version.kind().as_str(),
                    target: new.target.kind_str(),
                });
            }
            new.target.validate()?;
            if let Some(server) = new.target.server() {
                let host = new
                    .target_server
                    .ok_or(DomainError::AccessNotFound(new.target.access().as_str()))?;
                if host.id() != server {
                    return Err(DomainError::ServerMismatch);
                }
                let access = new.target.access();
                if !host.accesses().iter().any(|a| a.kind() == access) {
                    return Err(DomainError::AccessNotFound(access.as_str()));
                }
            }
            if built.iter().any(|b| b.target().overlaps(&new.target)) {
                return Err(DomainError::OverlappingRestoreTargets);
            }
            built.push(RestoreItem::new(
                new.id,
                new.version.id(),
                new.version.kind(),
                new.version.plan_id(),
                new.target.clone(),
                new.resource_plan,
            ));
        }
        let safety = if safety_backup && built.iter().any(RestoreItem::needs_safety_backup) {
            SafetyBackup::Before {
                runs: Vec::new(),
                versions: Vec::new(),
            }
        } else {
            SafetyBackup::Off
        };
        let mut job = Self {
            id,
            items: built,
            point_in_time,
            safety_backup: safety,
            state: RestoreState::Queued,
            cancel_requested: false,
            created_at: now,
            started_at: None,
            finished_at: None,
            events: Vec::new(),
        };
        let servers = job.servers();
        job.push(RestoreEvent::RestoreQueued {
            restore_id: id,
            servers,
            items: u32::try_from(job.items.len()).unwrap_or(u32::MAX),
            point_in_time,
            occurred_at: now,
        });
        Ok(job)
    }

    /// Rehydrates a job. **Only for repositories**: emits no events.
    #[must_use]
    pub fn restore(parts: RestoreJobParts) -> Self {
        let RestoreJobParts {
            id,
            items,
            point_in_time,
            safety_backup,
            state,
            cancel_requested,
            created_at,
            started_at,
            finished_at,
        } = parts;
        Self {
            id,
            items,
            point_in_time,
            safety_backup,
            state,
            cancel_requested,
            created_at,
            started_at,
            finished_at,
            events: Vec::new(),
        }
    }

    // --- Transitions -----------------------------------------------------------------------

    /// `Queued → Running`. Emits `RestoreStarted`.
    pub fn start(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.expect(RestoreState::Queued, "start")?;
        self.state = RestoreState::Running;
        self.started_at = Some(now);
        self.push(RestoreEvent::RestoreStarted {
            restore_id: self.id,
            occurred_at: now,
        });
        Ok(())
    }

    /// `Queued → Cancelled` at once (every item `Skipped`; emits `RestoreCancelled`), or, while
    /// `Running`, records the request: the pipeline cleans up and calls [`Self::finish`],
    /// which ends `Cancelled`.
    pub fn cancel(&mut self, now: Timestamp) -> Result<(), DomainError> {
        match self.state {
            RestoreState::Queued => {
                for item in &mut self.items {
                    item.cancel(now)?;
                }
                self.cancel_requested = true;
                self.state = RestoreState::Cancelled;
                self.finished_at = Some(now);
                self.push(RestoreEvent::RestoreCancelled {
                    restore_id: self.id,
                    occurred_at: now,
                });
                Ok(())
            }
            RestoreState::Running => {
                self.cancel_requested = true;
                Ok(())
            }
            other => Err(invalid(other, "cancel")),
        }
    }

    /// Starts a phase of an item (the first one starts the item). Emits
    /// `RestoreItemStarted` (first phase) and `RestoreItemPhaseStarted`.
    pub fn begin_item_phase(
        &mut self,
        item: RestoreItemId,
        phase: RestorePhase,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.expect(RestoreState::Running, "begin_item_phase")?;
        let restore_id = self.id;
        let it = self.item_mut(item)?;
        let first = it.begin_phase(phase, now)?;
        let (version_id, server_id, plan_id) =
            (it.version(), it.target().server(), it.resource_plan());
        if first {
            self.push(RestoreEvent::RestoreItemStarted {
                restore_id,
                item_id: item,
                version_id,
                server_id,
                plan_id,
                occurred_at: now,
            });
        }
        self.push(RestoreEvent::RestoreItemPhaseStarted {
            restore_id,
            item_id: item,
            phase,
            occurred_at: now,
        });
        Ok(())
    }

    /// Completes the open phase of an item. Emits `RestoreItemPhaseCompleted`.
    pub fn complete_item_phase(
        &mut self,
        item: RestoreItemId,
        phase: RestorePhase,
        bytes: ByteSize,
        items: u64,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.expect(RestoreState::Running, "complete_item_phase")?;
        let restore_id = self.id;
        self.item_mut(item)?
            .complete_phase(phase, bytes, items, now)?;
        self.push(RestoreEvent::RestoreItemPhaseCompleted {
            restore_id,
            item_id: item,
            phase,
            bytes,
            items,
            occurred_at: now,
        });
        Ok(())
    }

    /// An error (or the cancellation) stopped the phase in progress of an item: it is closed
    /// as failed (or cancelled) so the item can run its `Cleanup` before ending.
    pub fn interrupt_item_phase(
        &mut self,
        item: RestoreItemId,
        cancelled: bool,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.expect(RestoreState::Running, "interrupt_item_phase")?;
        self.item_mut(item)?.interrupt(cancelled, now)
    }

    /// Warnings of an item (a definer removed, a row count that differs…).
    pub fn add_item_warnings(
        &mut self,
        item: RestoreItemId,
        count: u32,
    ) -> Result<(), DomainError> {
        self.item_mut(item)?.add_warnings(count);
        Ok(())
    }

    /// `Running → Succeeded` for an item. Emits `RestoreItemSucceeded`.
    pub fn succeed_item(
        &mut self,
        item: RestoreItemId,
        outcome: ItemOutcome,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.expect(RestoreState::Running, "succeed_item")?;
        let restore_id = self.id;
        let it = self.item_mut(item)?;
        it.succeed(outcome)?;
        let event = RestoreEvent::RestoreItemSucceeded {
            restore_id,
            item_id: item,
            server_id: it.target().server(),
            plan_id: it.resource_plan(),
            items: outcome.items,
            bytes: outcome.bytes,
            warnings: it.warnings(),
            occurred_at: now,
        };
        self.push(event);
        Ok(())
    }

    /// An item failed (its other phases are closed as failed). Emits `RestoreItemFailed`.
    pub fn fail_item(
        &mut self,
        item: RestoreItemId,
        error: RunError,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.expect(RestoreState::Running, "fail_item")?;
        let restore_id = self.id;
        let it = self.item_mut(item)?;
        it.fail(error.clone(), now)?;
        let event = RestoreEvent::RestoreItemFailed {
            restore_id,
            item_id: item,
            server_id: it.target().server(),
            plan_id: it.resource_plan(),
            error,
            occurred_at: now,
        };
        self.push(event);
        Ok(())
    }

    /// A running item is interrupted (`Cancelled`) or a pending one is not executed
    /// (`Skipped`).
    pub fn cancel_item(&mut self, item: RestoreItemId, now: Timestamp) -> Result<(), DomainError> {
        self.expect(RestoreState::Running, "cancel_item")?;
        self.item_mut(item)?.cancel(now)
    }

    /// The safety backups finished: their runs and the versions now protected. Emits
    /// `RestoreSafetyBackupTaken`.
    pub fn record_safety_backup(
        &mut self,
        runs: Vec<RunId>,
        versions: Vec<VersionId>,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.expect(RestoreState::Running, "record_safety_backup")?;
        if !self.safety_backup.is_on() {
            return Err(invalid(self.state, "record_safety_backup"));
        }
        self.safety_backup = SafetyBackup::Before {
            runs: runs.clone(),
            versions: versions.clone(),
        };
        self.push(RestoreEvent::RestoreSafetyBackupTaken {
            restore_id: self.id,
            runs,
            versions,
            occurred_at: now,
        });
        Ok(())
    }

    /// `Running → terminal` once every item is terminal: `Cancelled` if a cancellation was
    /// requested, `Succeeded` if no item failed, `Failed` if none succeeded, otherwise
    /// `PartiallySucceeded`. Emits the matching event.
    pub fn finish(&mut self, now: Timestamp) -> Result<RestoreState, DomainError> {
        self.expect(RestoreState::Running, "finish")?;
        if let Some(open) = self.items.iter().find(|i| i.is_alive()) {
            return Err(DomainError::InvalidPhase {
                phase: open.current_phase().map_or("pending", RestorePhase::as_str),
                reason: "an item is still in progress".to_owned(),
            });
        }
        let succeeded = self.count(|s| matches!(s, ItemState::Succeeded));
        let failed = self.count(|s| matches!(s, ItemState::Failed(_)));
        let cancelled = self.count(|s| matches!(s, ItemState::Cancelled | ItemState::Skipped));
        let restore_id = self.id;
        let (state, event) =
            if self.cancel_requested || (cancelled > 0 && failed == 0 && succeeded == 0) {
                (
                    RestoreState::Cancelled,
                    RestoreEvent::RestoreCancelled {
                        restore_id,
                        occurred_at: now,
                    },
                )
            } else if failed == 0 && cancelled == 0 {
                (
                    RestoreState::Succeeded,
                    RestoreEvent::RestoreSucceeded {
                        restore_id,
                        occurred_at: now,
                    },
                )
            } else if succeeded == 0 {
                (
                    RestoreState::Failed,
                    RestoreEvent::RestoreFailed {
                        restore_id,
                        error: self.items.iter().find_map(|i| i.error().cloned()),
                        occurred_at: now,
                    },
                )
            } else {
                (
                    RestoreState::PartiallySucceeded,
                    RestoreEvent::RestorePartiallySucceeded {
                        restore_id,
                        succeeded,
                        failed: failed + cancelled,
                        occurred_at: now,
                    },
                )
            };
        self.state = state;
        self.finished_at = Some(now);
        self.push(event);
        Ok(state)
    }

    /// Takes the pending domain events.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    // --- Helpers ---------------------------------------------------------------------------

    fn push(&mut self, event: RestoreEvent) {
        self.events.push(DomainEvent::Restore(event));
    }

    fn expect(&self, state: RestoreState, action: &'static str) -> Result<(), DomainError> {
        if self.state == state {
            Ok(())
        } else {
            Err(invalid(self.state, action))
        }
    }

    fn item_mut(&mut self, id: RestoreItemId) -> Result<&mut RestoreItem, DomainError> {
        self.items
            .iter_mut()
            .find(|i| i.id() == id)
            .ok_or_else(|| DomainError::InvalidValue {
                field: "restore_item_id",
                reason: format!("{id} is not an item of the restore"),
            })
    }

    fn count(&self, pred: impl Fn(&ItemState) -> bool) -> u32 {
        u32::try_from(self.items.iter().filter(|i| pred(i.state())).count()).unwrap_or(u32::MAX)
    }

    // --- Getters ---------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> RestoreId {
        self.id
    }

    #[must_use]
    pub fn items(&self) -> &[RestoreItem] {
        &self.items
    }

    #[must_use]
    pub fn item(&self, id: RestoreItemId) -> Option<&RestoreItem> {
        self.items.iter().find(|i| i.id() == id)
    }

    #[must_use]
    pub const fn point_in_time(&self) -> Option<Timestamp> {
        self.point_in_time
    }

    #[must_use]
    pub const fn safety_backup(&self) -> &SafetyBackup {
        &self.safety_backup
    }

    /// Distinct plans to back up before restoring (empty when the safety backup is off).
    #[must_use]
    pub fn safety_plans(&self) -> Vec<PlanId> {
        if !self.safety_backup.is_on() {
            return Vec::new();
        }
        let mut plans: Vec<PlanId> = Vec::new();
        for plan in self
            .items
            .iter()
            // A resource that failed or was skipped is not written to: its copy would be a
            // "pre-restore" version of something nobody touches.
            .filter(|i| i.is_alive() && i.needs_safety_backup())
            .filter_map(RestoreItem::resource_plan)
        {
            if !plans.contains(&plan) {
                plans.push(plan);
            }
        }
        plans
    }

    /// Distinct servers written to, in item order.
    #[must_use]
    pub fn servers(&self) -> Vec<ServerId> {
        let mut out: Vec<ServerId> = Vec::new();
        for s in self.items.iter().filter_map(|i| i.target().server()) {
            if !out.contains(&s) {
                out.push(s);
            }
        }
        out
    }

    #[must_use]
    pub const fn state(&self) -> RestoreState {
        self.state
    }

    #[must_use]
    pub const fn is_cancel_requested(&self) -> bool {
        self.cancel_requested
    }

    #[must_use]
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub const fn started_at(&self) -> Option<Timestamp> {
        self.started_at
    }

    #[must_use]
    pub const fn finished_at(&self) -> Option<Timestamp> {
        self.finished_at
    }
}

fn invalid(from: RestoreState, action: &'static str) -> DomainError {
    DomainError::InvalidTransition {
        from: from.as_str(),
        action,
    }
}
