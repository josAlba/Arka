//! `BackupRun` aggregate and its state machine (SDD §6.4).

use arka_time::{SignedDuration, Timestamp};

use super::{
    ErrorCode, PhaseOutcome, PhaseRecord, PlanSnapshot, RunError, RunErrorKind, RunPhase, RunState,
    RunTrigger,
};
use crate::shared::{ByteSize, DomainError, DomainEvent, RunId, VersionId};

/// Why a queued run did not execute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SkipReason {
    /// Another run of the same plan is already in progress.
    AlreadyRunning,
    /// The removable volume of the source is not connected (SDD §6.3.1): not a failure, no
    /// retry, no alert, no retention.
    SourceVolumeAbsent,
}

impl SkipReason {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AlreadyRunning => "already_running",
            Self::SourceVolumeAbsent => "source_volume_absent",
        }
    }
}

/// One execution of a backup plan.
///
/// ```text
/// Queued ──start──▶ Running ──succeed──▶ Succeeded
///   │ │               │ ▲ └──fail──▶ Failed ◀──exhaust_retries── Retrying
///   │ └─cancel─▶ Cancelled ◀─cleanup_done── Cancelling ◀─cancel─┘ │ ▲
///   └─skip─▶ Skipped        Running ──fail_transient──▶ Retrying ─┘ │
///                           Running ◀──────────── retry ────────────┘
/// ```
///
/// `begin_phase`/`complete_phase` are the `Running → Running` (`advance`) transition; the
/// `Cleanup` phase may also run while `Cancelling`. Any other transition returns
/// [`DomainError::InvalidTransition`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupRun {
    id: RunId,
    plan: PlanSnapshot,
    trigger: RunTrigger,
    state: RunState,
    phases: Vec<PhaseRecord>,
    attempt: u8,
    produced: Option<VersionId>,
    error: Option<RunError>,
    skip_reason: Option<SkipReason>,
    queued_at: Timestamp,
    started_at: Option<Timestamp>,
    finished_at: Option<Timestamp>,
    events: Vec<DomainEvent>,
}

/// Raw state of a [`BackupRun`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunParts {
    pub id: RunId,
    pub plan: PlanSnapshot,
    pub trigger: RunTrigger,
    pub state: RunState,
    pub phases: Vec<PhaseRecord>,
    pub attempt: u8,
    pub produced: Option<VersionId>,
    pub error: Option<RunError>,
    pub skip_reason: Option<SkipReason>,
    pub queued_at: Timestamp,
    pub started_at: Option<Timestamp>,
    pub finished_at: Option<Timestamp>,
}

impl BackupRun {
    /// Creates a run in `Queued`. Emits `RunQueued`.
    #[must_use]
    pub fn queue(id: RunId, plan: PlanSnapshot, trigger: RunTrigger, now: Timestamp) -> Self {
        let mut run = Self {
            id,
            plan,
            trigger,
            state: RunState::Queued,
            phases: Vec::new(),
            attempt: 0,
            produced: None,
            error: None,
            skip_reason: None,
            queued_at: now,
            started_at: None,
            finished_at: None,
            events: Vec::new(),
        };
        run.events.push(DomainEvent::RunQueued {
            run_id: id,
            plan_id: run.plan.plan_id(),
            server_id: run.plan.server_id(),
            trigger,
            occurred_at: now,
        });
        run
    }

    /// Rehydrates a run from storage. **Only for repositories**: emits no events and does
    /// not re-validate transitions.
    #[must_use]
    pub fn restore(parts: RunParts) -> Self {
        let RunParts {
            id,
            plan,
            trigger,
            state,
            phases,
            attempt,
            produced,
            error,
            skip_reason,
            queued_at,
            started_at,
            finished_at,
        } = parts;
        Self {
            id,
            plan,
            trigger,
            state,
            phases,
            attempt,
            produced,
            error,
            skip_reason,
            queued_at,
            started_at,
            finished_at,
            events: Vec::new(),
        }
    }

    // --- Transitions ---------------------------------------------------------------------

    /// `Queued → Running` (attempt 1). Emits `RunStarted`.
    pub fn start(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Queued], "start")?;
        self.state = RunState::Running;
        self.attempt = 1;
        self.started_at = Some(now);
        self.push_started(now);
        Ok(())
    }

    /// `Queued → Skipped` (e.g. another run of the plan is in progress). Emits `RunSkipped`.
    pub fn skip(&mut self, reason: SkipReason, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Queued], "skip")?;
        self.state = RunState::Skipped;
        self.skip_reason = Some(reason);
        self.finished_at = Some(now);
        self.events.push(DomainEvent::RunSkipped {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            reason,
            occurred_at: now,
        });
        Ok(())
    }

    /// `Queued → Cancelled` (emits `RunCancelled`) or `Running | Retrying → Cancelling` (emits
    /// `RunCancellationRequested`; finish with [`Self::cleanup_done`]). Cancelling during the
    /// retry back-off must end as `Cancelled`, not `Failed`.
    pub fn cancel(&mut self, now: Timestamp) -> Result<(), DomainError> {
        match self.state {
            RunState::Queued => {
                self.finish_cancelled(now);
                Ok(())
            }
            RunState::Running | RunState::Retrying => {
                self.state = RunState::Cancelling;
                self.events.push(DomainEvent::RunCancellationRequested {
                    run_id: self.id,
                    plan_id: self.plan.plan_id(),
                    server_id: self.plan.server_id(),
                    occurred_at: now,
                });
                Ok(())
            }
            other => Err(invalid(other, "cancel")),
        }
    }

    /// `Cancelling → Cancelled` once staging and partial files are gone. Open phases are
    /// closed as cancelled. Emits `RunCancelled`.
    pub fn cleanup_done(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Cancelling], "cleanup_done")?;
        self.finish_cancelled(now);
        Ok(())
    }

    /// `Running → Running`: starts a phase of the current attempt. Phases go forward in
    /// pipeline order (phases may be skipped, e.g. straight to `Cleanup` after an error, and
    /// may overlap, e.g. `Extracting` and `Compressing` for files). While `Cancelling` only
    /// `Cleanup` may start. Emits `RunPhaseStarted`.
    pub fn begin_phase(&mut self, phase: RunPhase, now: Timestamp) -> Result<(), DomainError> {
        match self.state {
            RunState::Running => {}
            RunState::Cancelling if phase == RunPhase::Cleanup => {}
            other => return Err(invalid(other, "begin_phase")),
        }
        if let Some(last) = self.current_attempt_phases().map(PhaseRecord::phase).max()
            && phase <= last
        {
            return Err(DomainError::InvalidPhase {
                phase: phase.as_str(),
                reason: format!("cannot start after {last}"),
            });
        }
        self.phases
            .push(PhaseRecord::started(phase, self.attempt, now));
        self.events.push(DomainEvent::RunPhaseStarted {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            phase,
            attempt: self.attempt,
            occurred_at: now,
        });
        Ok(())
    }

    /// `Running → Running`: completes an open phase of the current attempt with the bytes
    /// and items it processed. Emits `RunPhaseCompleted`.
    pub fn complete_phase(
        &mut self,
        phase: RunPhase,
        bytes: ByteSize,
        items: u64,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Running, RunState::Cancelling], "complete_phase")?;
        let attempt = self.attempt;
        let record = self
            .phases
            .iter_mut()
            .find(|p| p.attempt() == attempt && p.phase() == phase && p.is_open())
            .ok_or_else(|| DomainError::InvalidPhase {
                phase: phase.as_str(),
                reason: "the phase is not in progress".to_owned(),
            })?;
        record.finish(PhaseOutcome::Completed, bytes, items, now);
        self.events.push(DomainEvent::RunPhaseCompleted {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            phase,
            attempt,
            bytes,
            items,
            occurred_at: now,
        });
        Ok(())
    }

    /// `Running → Succeeded`. Requires `Verifying`, `Storing` (the version is in its
    /// destination) and `Cataloging` completed in the current attempt and no phase in
    /// progress. Emits `RunSucceeded`.
    pub fn succeed(&mut self, version: VersionId, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Running], "succeed")?;
        for required in [RunPhase::Verifying, RunPhase::Storing, RunPhase::Cataloging] {
            if !self.phase_completed(required) {
                return Err(DomainError::PhaseNotCompleted(required.as_str()));
            }
        }
        if let Some(open) = self.current_attempt_phases().find(|p| p.is_open()) {
            return Err(DomainError::InvalidPhase {
                phase: open.phase().as_str(),
                reason: "still in progress".to_owned(),
            });
        }
        self.state = RunState::Succeeded;
        self.produced = Some(version);
        self.error = None;
        self.finished_at = Some(now);
        self.events.push(DomainEvent::RunSucceeded {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            version_id: version,
            occurred_at: now,
        });
        Ok(())
    }

    /// Closes as completed the phases still open in this attempt: the version is registered
    /// and only the bookkeeping of a phase failed. An open phase would keep the run active,
    /// and its plan would never copy again.
    pub fn settle_phases(&mut self, now: Timestamp) {
        self.close_open_phases(PhaseOutcome::Completed, now);
    }

    /// `Running → Failed`, for any error kind (a transient error with no retries left also
    /// ends here). Open phases are closed as failed. Emits `RunFailed`.
    pub fn fail(&mut self, error: RunError, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Running], "fail")?;
        self.close_open_phases(PhaseOutcome::Failed, now);
        self.finish_failed(error, now);
        Ok(())
    }

    /// `Running → Retrying` after a transient error, if retries are left
    /// (`attempt <= max_retries`). Open phases are closed as failed. Emits `RunRetrying`.
    pub fn fail_transient(&mut self, error: RunError, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Running], "fail_transient")?;
        if !error.is_transient() {
            return Err(DomainError::invalid(
                "run_error",
                "only transient errors can be retried",
            ));
        }
        if !self.has_retries_left() {
            return Err(DomainError::RetriesExhausted {
                attempt: self.attempt,
                max: self.max_retries(),
            });
        }
        self.close_open_phases(PhaseOutcome::Failed, now);
        self.state = RunState::Retrying;
        self.events.push(DomainEvent::RunRetrying {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            attempt: self.attempt,
            error: error.clone(),
            occurred_at: now,
        });
        self.error = Some(error);
        Ok(())
    }

    /// `Retrying → Running` with the next attempt (phases start again from `Preparing`).
    /// Emits `RunStarted`.
    pub fn retry(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Retrying], "retry")?;
        self.state = RunState::Running;
        self.attempt = self.attempt.saturating_add(1);
        self.error = None;
        self.push_started(now);
        Ok(())
    }

    /// `Retrying → Failed` (retries exhausted or abandoned). Emits `RunFailed` with the last
    /// error.
    pub fn exhaust_retries(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.expect_state(&[RunState::Retrying], "exhaust_retries")?;
        let error = self.error.clone().unwrap_or_else(|| {
            RunError::new(
                RunErrorKind::Transient,
                ErrorCode::from_static("RetriesExhausted"),
                "Se agotaron los reintentos",
            )
        });
        self.finish_failed(error, now);
        Ok(())
    }

    /// Takes the pending domain events.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    // --- Helpers -------------------------------------------------------------------------

    fn expect_state(&self, allowed: &[RunState], action: &'static str) -> Result<(), DomainError> {
        if allowed.contains(&self.state) {
            Ok(())
        } else {
            Err(invalid(self.state, action))
        }
    }

    fn current_attempt_phases(&self) -> impl Iterator<Item = &PhaseRecord> {
        let attempt = self.attempt;
        self.phases.iter().filter(move |p| p.attempt() == attempt)
    }

    fn close_open_phases(&mut self, outcome: PhaseOutcome, now: Timestamp) {
        for record in self.phases.iter_mut().filter(|p| p.is_open()) {
            let (bytes, items) = (record.bytes(), record.items());
            record.finish(outcome, bytes, items, now);
        }
    }

    fn finish_failed(&mut self, error: RunError, now: Timestamp) {
        self.state = RunState::Failed;
        self.finished_at = Some(now);
        self.events.push(DomainEvent::RunFailed {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            error: error.clone(),
            occurred_at: now,
        });
        self.error = Some(error);
    }

    fn finish_cancelled(&mut self, now: Timestamp) {
        self.close_open_phases(PhaseOutcome::Cancelled, now);
        self.state = RunState::Cancelled;
        self.error = Some(RunError::cancelled());
        self.finished_at = Some(now);
        self.events.push(DomainEvent::RunCancelled {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            occurred_at: now,
        });
    }

    fn push_started(&mut self, now: Timestamp) {
        self.events.push(DomainEvent::RunStarted {
            run_id: self.id,
            plan_id: self.plan.plan_id(),
            server_id: self.plan.server_id(),
            attempt: self.attempt,
            occurred_at: now,
        });
    }

    // --- Getters -------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> RunId {
        self.id
    }

    #[must_use]
    pub const fn plan(&self) -> &PlanSnapshot {
        &self.plan
    }

    #[must_use]
    pub const fn trigger(&self) -> RunTrigger {
        self.trigger
    }

    #[must_use]
    pub const fn state(&self) -> RunState {
        self.state
    }

    /// All phase records, across attempts, in start order.
    #[must_use]
    pub fn phases(&self) -> &[PhaseRecord] {
        &self.phases
    }

    /// The latest phase started in the current attempt.
    #[must_use]
    pub fn current_phase(&self) -> Option<RunPhase> {
        self.current_attempt_phases().map(PhaseRecord::phase).max()
    }

    /// Whether `phase` completed in the current attempt.
    #[must_use]
    pub fn phase_completed(&self, phase: RunPhase) -> bool {
        self.current_attempt_phases()
            .any(|p| p.phase() == phase && p.is_completed())
    }

    /// 0 while queued, 1 for the first attempt, +1 per retry.
    #[must_use]
    pub const fn attempt(&self) -> u8 {
        self.attempt
    }

    #[must_use]
    pub const fn max_retries(&self) -> u8 {
        self.plan.options().max_retries()
    }

    #[must_use]
    pub const fn has_retries_left(&self) -> bool {
        self.attempt <= self.max_retries()
    }

    #[must_use]
    pub const fn produced_version(&self) -> Option<VersionId> {
        self.produced
    }

    #[must_use]
    pub const fn error(&self) -> Option<&RunError> {
        self.error.as_ref()
    }

    #[must_use]
    pub const fn skip_reason(&self) -> Option<SkipReason> {
        self.skip_reason
    }

    #[must_use]
    pub const fn queued_at(&self) -> Timestamp {
        self.queued_at
    }

    #[must_use]
    pub const fn started_at(&self) -> Option<Timestamp> {
        self.started_at
    }

    #[must_use]
    pub const fn finished_at(&self) -> Option<Timestamp> {
        self.finished_at
    }

    /// From start to finish, once both are known.
    #[must_use]
    pub fn duration(&self) -> Option<SignedDuration> {
        Some(self.finished_at? - self.started_at?)
    }
}

fn invalid(from: RunState, action: &'static str) -> DomainError {
    DomainError::InvalidTransition {
        from: from.as_str(),
        action,
    }
}
