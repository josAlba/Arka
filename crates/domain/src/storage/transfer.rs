//! `DestinationTransfer` aggregate (SDD §6.11.2): passes the copies of a destination to
//! another one, moving or copying them, as a resumable job.

use chrono::{DateTime, Utc};

use super::{DestinationName, StorageEvent};
use crate::shared::{ByteSize, DestinationId, DomainError, DomainEvent, PlanId, TransferId};

/// Move (the source copies are released once verified in the new destination) or copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransferMode {
    Move,
    Copy,
}

impl TransferMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Move => "move",
            Self::Copy => "copy",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw {
            "move" => Ok(Self::Move),
            "copy" => Ok(Self::Copy),
            other => Err(DomainError::invalid(
                "transfer_mode",
                format!("unknown mode '{other}'"),
            )),
        }
    }
}

/// Which copies: those of every plan, or those of some plans.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferScope {
    All,
    /// Never empty, without repetitions.
    Plans(Vec<PlanId>),
}

impl TransferScope {
    /// Some plans (at least one; repetitions removed).
    pub fn plans(plans: impl IntoIterator<Item = PlanId>) -> Result<Self, DomainError> {
        let mut out: Vec<PlanId> = Vec::new();
        for p in plans {
            if !out.contains(&p) {
                out.push(p);
            }
        }
        if out.is_empty() {
            return Err(DomainError::InvalidTransfer("choose at least one plan"));
        }
        Ok(Self::Plans(out))
    }

    #[must_use]
    pub fn includes(&self, plan: PlanId) -> bool {
        match self {
            Self::All => true,
            Self::Plans(plans) => plans.contains(&plan),
        }
    }
}

/// `Queued → Copying → Retargeting → Cleaning → Succeeded | Failed | Cancelled`. The final
/// pass (versions stored in the source meanwhile) runs in `Retargeting`; `Cleaning` only
/// happens with `Move`. A resumable failure goes back to `Queued` with "Reanudar".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransferState {
    Queued,
    Copying,
    Retargeting,
    Cleaning,
    Succeeded,
    Failed { resumable: bool, reason: String },
    Cancelled,
}

impl TransferState {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Copying => "copying",
            Self::Retargeting => "retargeting",
            Self::Cleaning => "cleaning",
            Self::Succeeded => "succeeded",
            Self::Failed { .. } => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    /// Queued or running: the retention of both destinations waits, and no other transfer
    /// may use them.
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(
            self,
            Self::Queued | Self::Copying | Self::Retargeting | Self::Cleaning
        )
    }

    #[must_use]
    pub const fn is_running(&self) -> bool {
        matches!(self, Self::Copying | Self::Retargeting | Self::Cleaning)
    }
}

/// The counts of a transfer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TransferProgress {
    /// Versions of the scope available in the source (at the last pass).
    pub versions_total: u32,
    /// Copied and verified in the new destination.
    pub copied: u32,
    /// Already in the new destination with the same SHA-256 (skipped).
    pub already_present: u32,
    /// Do not fit in the new destination (FAT32 with > 4 GB): skipped, kept in the source.
    pub too_large: u32,
    /// Could not be copied (unreadable in the source, different SHA-256): skipped, kept in
    /// the source.
    pub failed: u32,
    /// Released from the source (`Move`).
    pub released: u32,
    pub bytes_total: ByteSize,
    pub bytes_done: ByteSize,
}

/// Raw state of a [`DestinationTransfer`], used only by repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransferParts {
    pub id: TransferId,
    pub from: DestinationId,
    pub to: DestinationId,
    pub from_name: DestinationName,
    pub to_name: DestinationName,
    pub mode: TransferMode,
    pub scope: TransferScope,
    pub retarget_plans: bool,
    pub remove_source: bool,
    pub state: TransferState,
    pub progress: TransferProgress,
    pub created_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    pub version: u64,
}

/// See the module docs. Invariants: two different destinations; `remove_source` only when
/// moving; the counters only change while it runs; final states (`Succeeded`, `Cancelled`,
/// a failure that cannot be resumed) never change again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestinationTransfer {
    id: TransferId,
    from: DestinationId,
    to: DestinationId,
    from_name: DestinationName,
    to_name: DestinationName,
    mode: TransferMode,
    scope: TransferScope,
    retarget_plans: bool,
    remove_source: bool,
    state: TransferState,
    progress: TransferProgress,
    created_at: DateTime<Utc>,
    finished_at: Option<DateTime<Utc>>,
    version: u64,
    events: Vec<DomainEvent>,
}

/// One side of a transfer: the destination and its name (kept for the activity).
pub type TransferSide = (DestinationId, DestinationName);

impl DestinationTransfer {
    /// Queues a transfer. Emits `DestinationTransferStarted`.
    #[allow(clippy::too_many_arguments)]
    pub fn start(
        id: TransferId,
        from: TransferSide,
        to: TransferSide,
        mode: TransferMode,
        scope: TransferScope,
        retarget_plans: bool,
        remove_source: bool,
        now: DateTime<Utc>,
    ) -> Result<Self, DomainError> {
        if from.0 == to.0 {
            return Err(DomainError::InvalidTransfer(
                "the new destination is the same as the source",
            ));
        }
        if remove_source && mode != TransferMode::Move {
            return Err(DomainError::InvalidTransfer(
                "only a move can remove the source destination",
            ));
        }
        let mut transfer = Self {
            id,
            from: from.0,
            to: to.0,
            from_name: from.1,
            to_name: to.1,
            mode,
            scope,
            retarget_plans,
            remove_source,
            state: TransferState::Queued,
            progress: TransferProgress::default(),
            created_at: now,
            finished_at: None,
            version: 0,
            events: Vec::new(),
        };
        transfer.push_started(now);
        Ok(transfer)
    }

    /// Rehydrates a transfer. **Only for repositories**: emits no events.
    #[must_use]
    pub fn restore(parts: TransferParts) -> Self {
        let TransferParts {
            id,
            from,
            to,
            from_name,
            to_name,
            mode,
            scope,
            retarget_plans,
            remove_source,
            state,
            progress,
            created_at,
            finished_at,
            version,
        } = parts;
        Self {
            id,
            from,
            to,
            from_name,
            to_name,
            mode,
            scope,
            retarget_plans,
            remove_source,
            state,
            progress,
            created_at,
            finished_at,
            version,
            events: Vec::new(),
        }
    }

    fn push_started(&mut self, now: DateTime<Utc>) {
        self.push(StorageEvent::DestinationTransferStarted {
            transfer_id: self.id,
            from: self.from,
            to: self.to,
            from_name: self.from_name.clone(),
            to_name: self.to_name.clone(),
            mode: self.mode,
            occurred_at: now,
        });
    }

    fn invalid(&self, action: &'static str) -> DomainError {
        DomainError::InvalidTransition {
            from: self.state.as_str(),
            action,
        }
    }

    /// `Queued → Copying`: the runtime picked it up. The counters start again (a resumed
    /// transfer skips what is already there).
    pub fn begin(&mut self) -> Result<(), DomainError> {
        if self.state != TransferState::Queued {
            return Err(self.invalid("begin a transfer"));
        }
        self.state = TransferState::Copying;
        self.progress = TransferProgress::default();
        Ok(())
    }

    /// The versions of a pass are known: adds them to the totals.
    pub fn plan_pass(&mut self, versions: u32, bytes: ByteSize) -> Result<(), DomainError> {
        self.ensure_copying("plan a pass")?;
        self.progress.versions_total = self.progress.versions_total.saturating_add(versions);
        self.progress.bytes_total = self.progress.bytes_total.saturating_add(bytes);
        Ok(())
    }

    fn ensure_copying(&self, action: &'static str) -> Result<(), DomainError> {
        if matches!(
            self.state,
            TransferState::Copying | TransferState::Retargeting
        ) {
            Ok(())
        } else {
            Err(self.invalid(action))
        }
    }

    /// A version was copied and verified in the new destination.
    pub fn record_copied(&mut self, bytes: ByteSize) -> Result<(), DomainError> {
        self.ensure_copying("record a copy")?;
        self.progress.copied += 1;
        self.progress.bytes_done = self.progress.bytes_done.saturating_add(bytes);
        Ok(())
    }

    /// A version was already in the new destination with the same SHA-256.
    pub fn record_present(&mut self, bytes: ByteSize) -> Result<(), DomainError> {
        self.ensure_copying("record a present copy")?;
        self.progress.already_present += 1;
        self.progress.bytes_done = self.progress.bytes_done.saturating_add(bytes);
        Ok(())
    }

    /// A version does not fit in the file system of the new destination.
    pub fn record_too_large(&mut self, bytes: ByteSize) -> Result<(), DomainError> {
        self.ensure_copying("record a version too large")?;
        self.progress.too_large += 1;
        self.progress.bytes_done = self.progress.bytes_done.saturating_add(bytes);
        Ok(())
    }

    /// A version could not be copied (it stays in the source).
    pub fn record_failed(&mut self, bytes: ByteSize) -> Result<(), DomainError> {
        self.ensure_copying("record a failed copy")?;
        self.progress.failed += 1;
        self.progress.bytes_done = self.progress.bytes_done.saturating_add(bytes);
        Ok(())
    }

    /// `Copying → Retargeting`: the plans switch to the new destination, then the final pass.
    pub fn begin_retargeting(&mut self) -> Result<(), DomainError> {
        if self.state != TransferState::Copying {
            return Err(self.invalid("retarget the plans"));
        }
        self.state = TransferState::Retargeting;
        Ok(())
    }

    /// `Retargeting → Cleaning` (only `Move`): the verified copies leave the source.
    pub fn begin_cleaning(&mut self) -> Result<(), DomainError> {
        if self.state != TransferState::Retargeting || self.mode != TransferMode::Move {
            return Err(self.invalid("clean the source"));
        }
        self.state = TransferState::Cleaning;
        Ok(())
    }

    /// A copy of the source was released (it was verified in the new destination).
    pub fn record_released(&mut self) -> Result<(), DomainError> {
        if self.state != TransferState::Cleaning {
            return Err(self.invalid("release a copy"));
        }
        self.progress.released += 1;
        Ok(())
    }

    /// Done. Emits `DestinationTransferCompleted`.
    pub fn succeed(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
        let expected = match self.mode {
            TransferMode::Move => TransferState::Cleaning,
            TransferMode::Copy => TransferState::Retargeting,
        };
        if self.state != expected {
            return Err(self.invalid("finish a transfer"));
        }
        self.state = TransferState::Succeeded;
        self.finished_at = Some(now);
        let p = self.progress;
        self.push(StorageEvent::DestinationTransferCompleted {
            transfer_id: self.id,
            from: self.from,
            to: self.to,
            from_name: self.from_name.clone(),
            to_name: self.to_name.clone(),
            mode: self.mode,
            copied: p.copied,
            skipped: p.already_present + p.too_large,
            failed: p.failed,
            bytes: p.bytes_done,
            occurred_at: now,
        });
        Ok(())
    }

    /// Failed. `resumable`: a transient error (network, unmounted volume) that "Reanudar"
    /// continues; `culprit`: the destination that caused it. Emits
    /// `DestinationTransferFailed`.
    pub fn fail(
        &mut self,
        culprit: DestinationId,
        resumable: bool,
        reason: impl Into<String>,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        if !self.state.is_active() {
            return Err(self.invalid("fail a transfer"));
        }
        let reason = reason.into();
        self.state = TransferState::Failed {
            resumable,
            reason: reason.clone(),
        };
        self.finished_at = Some(now);
        self.push(StorageEvent::DestinationTransferFailed {
            transfer_id: self.id,
            from: self.from,
            to: self.to,
            from_name: self.from_name.clone(),
            to_name: self.to_name.clone(),
            culprit,
            resumable,
            reason,
            occurred_at: now,
        });
        Ok(())
    }

    /// "Reanudar" a resumable failure: back to `Queued`. Emits
    /// `DestinationTransferStarted`.
    pub fn resume(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
        if !matches!(
            self.state,
            TransferState::Failed {
                resumable: true,
                ..
            }
        ) {
            return Err(self.invalid("resume a transfer"));
        }
        self.state = TransferState::Queued;
        self.finished_at = None;
        self.push_started(now);
        Ok(())
    }

    /// Cancelled (queued, running or paused by a failure). What was copied stays recorded in
    /// the new destination and the source is untouched. Emits
    /// `DestinationTransferCancelled`.
    pub fn cancel(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
        let paused = matches!(
            self.state,
            TransferState::Failed {
                resumable: true,
                ..
            }
        );
        if !self.state.is_active() && !paused {
            return Err(self.invalid("cancel a transfer"));
        }
        self.state = TransferState::Cancelled;
        self.finished_at = Some(now);
        self.push(StorageEvent::DestinationTransferCancelled {
            transfer_id: self.id,
            from: self.from,
            to: self.to,
            from_name: self.from_name.clone(),
            to_name: self.to_name.clone(),
            occurred_at: now,
        });
        Ok(())
    }

    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    fn push(&mut self, event: StorageEvent) {
        self.events.push(DomainEvent::Storage(event));
    }

    // --- Getters -------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> TransferId {
        self.id
    }

    #[must_use]
    pub const fn from(&self) -> DestinationId {
        self.from
    }

    #[must_use]
    pub const fn to(&self) -> DestinationId {
        self.to
    }

    #[must_use]
    pub const fn from_name(&self) -> &DestinationName {
        &self.from_name
    }

    #[must_use]
    pub const fn to_name(&self) -> &DestinationName {
        &self.to_name
    }

    #[must_use]
    pub const fn mode(&self) -> TransferMode {
        self.mode
    }

    #[must_use]
    pub const fn scope(&self) -> &TransferScope {
        &self.scope
    }

    #[must_use]
    pub const fn retarget_plans(&self) -> bool {
        self.retarget_plans
    }

    #[must_use]
    pub const fn remove_source(&self) -> bool {
        self.remove_source
    }

    #[must_use]
    pub const fn state(&self) -> &TransferState {
        &self.state
    }

    #[must_use]
    pub const fn progress(&self) -> TransferProgress {
        self.progress
    }

    #[must_use]
    pub const fn created_at(&self) -> DateTime<Utc> {
        self.created_at
    }

    #[must_use]
    pub const fn finished_at(&self) -> Option<DateTime<Utc>> {
        self.finished_at
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Whether `destination` is one of its two sides.
    #[must_use]
    pub fn touches(&self, destination: DestinationId) -> bool {
        self.from == destination || self.to == destination
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 28, 10, 0, 0).unwrap()
    }

    fn side(name: &str) -> TransferSide {
        (DestinationId::new(), DestinationName::new(name).unwrap())
    }

    fn transfer(mode: TransferMode) -> DestinationTransfer {
        DestinationTransfer::start(
            TransferId::new(),
            side("Disco viejo"),
            side("Disco nuevo"),
            mode,
            TransferScope::All,
            true,
            false,
            now(),
        )
        .unwrap()
    }

    #[test]
    fn rejects_invalid_transfers() {
        let a = side("A");
        assert!(
            DestinationTransfer::start(
                TransferId::new(),
                a.clone(),
                a,
                TransferMode::Move,
                TransferScope::All,
                true,
                false,
                now()
            )
            .is_err()
        );
        assert!(
            DestinationTransfer::start(
                TransferId::new(),
                side("A"),
                side("B"),
                TransferMode::Copy,
                TransferScope::All,
                true,
                true,
                now()
            )
            .is_err()
        );
        assert!(TransferScope::plans([]).is_err());
        let p = PlanId::new();
        assert_eq!(
            TransferScope::plans([p, p]).unwrap(),
            TransferScope::Plans(vec![p])
        );
    }

    #[test]
    fn a_move_goes_through_every_phase() {
        let mut t = transfer(TransferMode::Move);
        t.begin().unwrap();
        t.plan_pass(2, ByteSize::new(20)).unwrap();
        t.record_copied(ByteSize::new(10)).unwrap();
        t.record_present(ByteSize::new(10)).unwrap();
        assert!(t.record_released().is_err());
        t.begin_retargeting().unwrap();
        assert!(t.succeed(now()).is_err());
        t.begin_cleaning().unwrap();
        t.record_released().unwrap();
        t.succeed(now()).unwrap();
        assert!(t.cancel(now()).is_err());
        let names: Vec<_> = t.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            ["DestinationTransferStarted", "DestinationTransferCompleted"]
        );
        assert_eq!(t.progress().released, 1);
    }

    #[test]
    fn a_copy_never_cleans() {
        let mut t = transfer(TransferMode::Copy);
        t.begin().unwrap();
        t.begin_retargeting().unwrap();
        assert!(t.begin_cleaning().is_err());
        t.succeed(now()).unwrap();
    }

    #[test]
    fn failures_resume_or_cancel() {
        let mut t = transfer(TransferMode::Move);
        t.begin().unwrap();
        t.fail(t.to(), true, "Disco desconectado", now()).unwrap();
        assert!(!t.state().is_active());
        t.resume(now()).unwrap();
        assert_eq!(t.state(), &TransferState::Queued);
        t.begin().unwrap();
        t.fail(t.from(), false, "Sin permiso", now()).unwrap();
        assert!(t.resume(now()).is_err());
        assert!(t.cancel(now()).is_err());
        let mut u = transfer(TransferMode::Move);
        u.begin().unwrap();
        u.fail(u.to(), true, "x", now()).unwrap();
        u.cancel(now()).unwrap();
        assert_eq!(u.state(), &TransferState::Cancelled);
    }
}
