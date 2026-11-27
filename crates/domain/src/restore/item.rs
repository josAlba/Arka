//! An item of a restore job: one version written to one target.

use chrono::{DateTime, Utc};

use super::{ItemState, RestorePhase, RestorePhaseRecord, RestoreTarget};
use crate::execution::{PhaseOutcome, RunError};
use crate::shared::{ByteSize, DomainError, PlanId, RestoreItemId, VersionId};
use crate::tasks::SourceKind;

/// What a finished item restored.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemOutcome {
    /// Rows (database) or files written.
    pub items: u64,
    pub bytes: ByteSize,
    /// Files left untouched by the `Skip` conflict policy.
    pub skipped: u64,
}

/// One version restored to one target (SDD §6.12). Mutated only through its job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreItem {
    id: RestoreItemId,
    version: VersionId,
    version_kind: SourceKind,
    /// The plan that produced the version.
    version_plan: PlanId,
    target: RestoreTarget,
    /// The plan that backs up the target resource, if any: its backup is the safety backup
    /// and its line shows "Restaurando".
    resource_plan: Option<PlanId>,
    state: ItemState,
    phases: Vec<RestorePhaseRecord>,
    warnings: u32,
    outcome: ItemOutcome,
}

/// Raw state of a [`RestoreItem`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreItemParts {
    pub id: RestoreItemId,
    pub version: VersionId,
    pub version_kind: SourceKind,
    pub version_plan: PlanId,
    pub target: RestoreTarget,
    pub resource_plan: Option<PlanId>,
    pub state: ItemState,
    pub phases: Vec<RestorePhaseRecord>,
    pub warnings: u32,
    pub outcome: ItemOutcome,
}

impl RestoreItem {
    pub(crate) const fn new(
        id: RestoreItemId,
        version: VersionId,
        version_kind: SourceKind,
        version_plan: PlanId,
        target: RestoreTarget,
        resource_plan: Option<PlanId>,
    ) -> Self {
        Self {
            id,
            version,
            version_kind,
            version_plan,
            target,
            resource_plan,
            state: ItemState::Pending,
            phases: Vec::new(),
            warnings: 0,
            outcome: ItemOutcome {
                items: 0,
                bytes: ByteSize::ZERO,
                skipped: 0,
            },
        }
    }

    /// Rehydrates an item. **Only for repositories.**
    #[must_use]
    pub fn restore(parts: RestoreItemParts) -> Self {
        let RestoreItemParts {
            id,
            version,
            version_kind,
            version_plan,
            target,
            resource_plan,
            state,
            phases,
            warnings,
            outcome,
        } = parts;
        Self {
            id,
            version,
            version_kind,
            version_plan,
            target,
            resource_plan,
            state,
            phases,
            warnings,
            outcome,
        }
    }

    // --- Transitions (through the job) ---------------------------------------------------

    /// Starts a phase. Phases go forward in pipeline order (they may be skipped, e.g. straight
    /// to `Cleanup` after an error). Returns `true` if it is the first phase of the item.
    pub(crate) fn begin_phase(
        &mut self,
        phase: RestorePhase,
        now: DateTime<Utc>,
    ) -> Result<bool, DomainError> {
        if self.state.is_terminal() {
            return Err(invalid(&self.state, "begin_phase"));
        }
        if let Some(open) = self.phases.iter().find(|p| p.is_open()) {
            return Err(DomainError::InvalidPhase {
                phase: phase.as_str(),
                reason: format!("{} is still in progress", open.phase()),
            });
        }
        if let Some(last) = self.phases.iter().map(RestorePhaseRecord::phase).max()
            && phase <= last
        {
            return Err(DomainError::InvalidPhase {
                phase: phase.as_str(),
                reason: format!("cannot start after {last}"),
            });
        }
        let first = matches!(self.state, ItemState::Pending);
        self.state = ItemState::Running(phase);
        self.phases.push(RestorePhaseRecord::started(phase, now));
        Ok(first)
    }

    pub(crate) fn complete_phase(
        &mut self,
        phase: RestorePhase,
        bytes: ByteSize,
        items: u64,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        if !matches!(self.state, ItemState::Running(_)) {
            return Err(invalid(&self.state, "complete_phase"));
        }
        let record = self
            .phases
            .iter_mut()
            .find(|p| p.phase() == phase && p.is_open())
            .ok_or_else(|| DomainError::InvalidPhase {
                phase: phase.as_str(),
                reason: "the phase is not in progress".to_owned(),
            })?;
        record.finish(PhaseOutcome::Completed, bytes, items, now);
        Ok(())
    }

    /// Closes the phase in progress as failed (or cancelled) so `Cleanup` can start.
    pub(crate) fn interrupt(
        &mut self,
        cancelled: bool,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        if !matches!(self.state, ItemState::Running(_)) {
            return Err(invalid(&self.state, "interrupt"));
        }
        let outcome = if cancelled {
            PhaseOutcome::Cancelled
        } else {
            PhaseOutcome::Failed
        };
        self.close_open_phases(outcome, now);
        Ok(())
    }

    pub(crate) const fn add_warnings(&mut self, count: u32) {
        self.warnings = self.warnings.saturating_add(count);
    }

    /// `Running → Succeeded`: needs `Verifying`, `Restoring` and `Validating` completed and
    /// no phase in progress.
    pub(crate) fn succeed(&mut self, outcome: ItemOutcome) -> Result<(), DomainError> {
        if !matches!(self.state, ItemState::Running(_)) {
            return Err(invalid(&self.state, "succeed"));
        }
        for required in [
            RestorePhase::Verifying,
            RestorePhase::Restoring,
            RestorePhase::Validating,
        ] {
            if !self.phase_completed(required) {
                return Err(DomainError::PhaseNotCompleted(required.as_str()));
            }
        }
        if let Some(open) = self.phases.iter().find(|p| p.is_open()) {
            return Err(DomainError::InvalidPhase {
                phase: open.phase().as_str(),
                reason: "still in progress".to_owned(),
            });
        }
        self.state = ItemState::Succeeded;
        self.outcome = outcome;
        Ok(())
    }

    /// `Pending | Running → Failed`. Open phases are closed as failed.
    pub(crate) fn fail(&mut self, error: RunError, now: DateTime<Utc>) -> Result<(), DomainError> {
        if self.state.is_terminal() {
            return Err(invalid(&self.state, "fail"));
        }
        self.close_open_phases(PhaseOutcome::Failed, now);
        self.state = ItemState::Failed(error);
        Ok(())
    }

    /// `Running → Cancelled` (open phases closed as cancelled) or `Pending → Skipped`.
    pub(crate) fn cancel(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
        match self.state {
            ItemState::Pending => self.state = ItemState::Skipped,
            ItemState::Running(_) => {
                self.close_open_phases(PhaseOutcome::Cancelled, now);
                self.state = ItemState::Cancelled;
            }
            _ => return Err(invalid(&self.state, "cancel")),
        }
        Ok(())
    }

    fn close_open_phases(&mut self, outcome: PhaseOutcome, now: DateTime<Utc>) {
        for record in self.phases.iter_mut().filter(|p| p.is_open()) {
            let (bytes, items) = (record.bytes(), record.items());
            record.finish(outcome, bytes, items, now);
        }
    }

    // --- Getters ---------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> RestoreItemId {
        self.id
    }

    #[must_use]
    pub const fn version(&self) -> VersionId {
        self.version
    }

    #[must_use]
    pub const fn version_kind(&self) -> SourceKind {
        self.version_kind
    }

    #[must_use]
    pub const fn version_plan(&self) -> PlanId {
        self.version_plan
    }

    #[must_use]
    pub const fn target(&self) -> &RestoreTarget {
        &self.target
    }

    #[must_use]
    pub const fn resource_plan(&self) -> Option<PlanId> {
        self.resource_plan
    }

    #[must_use]
    pub const fn state(&self) -> &ItemState {
        &self.state
    }

    #[must_use]
    pub fn phases(&self) -> &[RestorePhaseRecord] {
        &self.phases
    }

    /// The phase in progress (or the last one started).
    #[must_use]
    pub fn current_phase(&self) -> Option<RestorePhase> {
        self.phases.iter().map(RestorePhaseRecord::phase).max()
    }

    #[must_use]
    pub fn phase_completed(&self, phase: RestorePhase) -> bool {
        self.phases
            .iter()
            .any(|p| p.phase() == phase && p.is_completed())
    }

    #[must_use]
    pub const fn warnings(&self) -> u32 {
        self.warnings
    }

    #[must_use]
    pub const fn outcome(&self) -> ItemOutcome {
        self.outcome
    }

    /// The error of a failed item.
    #[must_use]
    pub const fn error(&self) -> Option<&RunError> {
        match &self.state {
            ItemState::Failed(e) => Some(e),
            _ => None,
        }
    }

    /// Replaces a database or overwrites files of a resource that has a plan: a safety
    /// backup of that plan protects it.
    #[must_use]
    pub const fn needs_safety_backup(&self) -> bool {
        self.resource_plan.is_some() && self.target.is_destructive()
    }

    /// Started and not finished.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        matches!(self.state, ItemState::Running(_))
    }

    #[must_use]
    pub const fn is_alive(&self) -> bool {
        !self.state.is_terminal()
    }

    /// Duration from the first phase to the end of the last one.
    #[must_use]
    pub fn duration(&self) -> Option<chrono::TimeDelta> {
        let start = self.phases.first()?.started_at();
        let end = self
            .phases
            .iter()
            .filter_map(RestorePhaseRecord::finished_at)
            .max()?;
        Some(end - start)
    }
}

fn invalid(from: &ItemState, action: &'static str) -> DomainError {
    DomainError::InvalidTransition {
        from: from.as_str(),
        action,
    }
}
