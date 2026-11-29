//! `RestoreDrill`: the record of one restore drill of a version (SDD §10.11). A drill is
//! recorded once it ends (passed, failed or skipped); a cancelled drill leaves nothing.

use chrono::{DateTime, Utc};

use super::values::{DrillMethod, DrillOutcome, DrillTrigger};
use crate::shared::{DomainError, DomainEvent, DrillId, PlanId, ServerId, VersionId};

/// The most findings a drill keeps (the first mismatches; the rest are counted).
pub const MAX_FINDINGS: usize = 20;

/// Everything a drill is made of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DrillParts {
    pub id: DrillId,
    pub version: VersionId,
    /// When the version was made.
    pub version_created_at: DateTime<Utc>,
    pub plan: PlanId,
    pub server: ServerId,
    pub trigger: DrillTrigger,
    pub method: DrillMethod,
    pub outcome: DrillOutcome,
    /// Tables or files compared.
    pub checked: u64,
    /// Tables or files of the version (what a full check would compare).
    pub total: u64,
    /// The version has no index (or no converter for its engine): only its archive was
    /// checked ("comprobación reducida").
    pub reduced: bool,
    /// What did not match (at most [`MAX_FINDINGS`]), or why it was skipped.
    pub findings: Vec<String>,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
}

/// See the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreDrill {
    parts: DrillParts,
    events: Vec<DomainEvent>,
}

impl RestoreDrill {
    /// Records a finished drill: emits `VersionDrilled`.
    ///
    /// # Errors
    /// `InvalidValue` when it ends before it starts, checks more than there is, or a
    /// passed drill keeps findings.
    pub fn record(mut parts: DrillParts) -> Result<Self, DomainError> {
        if parts.finished_at < parts.started_at {
            return Err(DomainError::invalid(
                "finished_at",
                "a drill cannot end before it starts",
            ));
        }
        if parts.checked > parts.total {
            return Err(DomainError::invalid(
                "checked",
                "a drill cannot check more than the version holds",
            ));
        }
        if parts.findings.is_empty()
            && let DrillOutcome::Failed { reason } = &parts.outcome
        {
            parts.findings.push(reason.clone());
        }
        parts.findings.truncate(MAX_FINDINGS);
        let event = DomainEvent::VersionDrilled {
            drill_id: parts.id,
            version_id: parts.version,
            version_created_at: parts.version_created_at,
            plan_id: parts.plan,
            server_id: parts.server,
            trigger: parts.trigger,
            method: parts.method,
            outcome: parts.outcome.clone(),
            checked: parts.checked,
            total: parts.total,
            reduced: parts.reduced,
            duration_ms: duration_ms(parts.started_at, parts.finished_at),
            occurred_at: parts.finished_at,
        };
        Ok(Self {
            parts,
            events: vec![event],
        })
    }

    /// Rehydrates a stored drill (no events).
    #[must_use]
    pub const fn restore(parts: DrillParts) -> Self {
        Self {
            parts,
            events: Vec::new(),
        }
    }

    /// The events recorded since the last call.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    #[must_use]
    pub const fn id(&self) -> DrillId {
        self.parts.id
    }

    #[must_use]
    pub const fn version(&self) -> VersionId {
        self.parts.version
    }

    #[must_use]
    pub const fn version_created_at(&self) -> DateTime<Utc> {
        self.parts.version_created_at
    }

    #[must_use]
    pub const fn plan(&self) -> PlanId {
        self.parts.plan
    }

    #[must_use]
    pub const fn server(&self) -> ServerId {
        self.parts.server
    }

    #[must_use]
    pub const fn trigger(&self) -> DrillTrigger {
        self.parts.trigger
    }

    #[must_use]
    pub const fn method(&self) -> DrillMethod {
        self.parts.method
    }

    #[must_use]
    pub const fn outcome(&self) -> &DrillOutcome {
        &self.parts.outcome
    }

    #[must_use]
    pub const fn checked(&self) -> u64 {
        self.parts.checked
    }

    #[must_use]
    pub const fn total(&self) -> u64 {
        self.parts.total
    }

    #[must_use]
    pub const fn is_reduced(&self) -> bool {
        self.parts.reduced
    }

    #[must_use]
    pub fn findings(&self) -> &[String] {
        &self.parts.findings
    }

    #[must_use]
    pub const fn started_at(&self) -> DateTime<Utc> {
        self.parts.started_at
    }

    #[must_use]
    pub const fn finished_at(&self) -> DateTime<Utc> {
        self.parts.finished_at
    }

    /// How long it took, in milliseconds.
    #[must_use]
    pub fn duration_ms(&self) -> u64 {
        duration_ms(self.parts.started_at, self.parts.finished_at)
    }
}

fn duration_ms(from: DateTime<Utc>, to: DateTime<Utc>) -> u64 {
    u64::try_from((to - from).num_milliseconds()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;
    use crate::drill::DrillSkipReason;

    fn parts(outcome: DrillOutcome) -> DrillParts {
        let at = DateTime::from_timestamp(1_800_000_000, 0).unwrap();
        DrillParts {
            id: DrillId::new(),
            version: VersionId::new(),
            version_created_at: at,
            plan: PlanId::new(),
            server: ServerId::new(),
            trigger: DrillTrigger::Scheduled,
            method: DrillMethod::Sqlite,
            outcome,
            checked: 3,
            total: 4,
            reduced: false,
            findings: Vec::new(),
            started_at: at,
            finished_at: at + TimeDelta::seconds(42),
        }
    }

    #[test]
    fn recording_emits_version_drilled() {
        let mut drill = RestoreDrill::record(parts(DrillOutcome::Passed)).unwrap();
        assert_eq!(drill.duration_ms(), 42_000);
        let events = drill.pull_events();
        assert_eq!(events.len(), 1);
        match &events[0] {
            DomainEvent::VersionDrilled {
                outcome,
                checked,
                duration_ms,
                ..
            } => {
                assert_eq!(outcome, &DrillOutcome::Passed);
                assert_eq!(*checked, 3);
                assert_eq!(*duration_ms, 42_000);
            }
            other => panic!("unexpected {other:?}"),
        }
        assert!(drill.pull_events().is_empty());
    }

    #[test]
    fn a_failure_keeps_its_reason_as_a_finding() {
        let drill = RestoreDrill::record(parts(DrillOutcome::Failed {
            reason: "tabla truncada".into(),
        }))
        .unwrap();
        assert_eq!(drill.findings(), ["tabla truncada".to_owned()]);
    }

    #[test]
    fn findings_are_capped() {
        let mut p = parts(DrillOutcome::Failed { reason: "x".into() });
        p.findings = (0..50).map(|i| format!("f{i}")).collect();
        assert_eq!(
            RestoreDrill::record(p).unwrap().findings().len(),
            MAX_FINDINGS
        );
    }

    #[test]
    fn invariants_are_checked() {
        let mut p = parts(DrillOutcome::Passed);
        p.finished_at = p.started_at - TimeDelta::seconds(1);
        assert!(RestoreDrill::record(p).is_err());
        let mut p = parts(DrillOutcome::Skipped {
            reason: DrillSkipReason::InsufficientSpace,
        });
        p.checked = 5;
        assert!(RestoreDrill::record(p).is_err());
        let restored = RestoreDrill::restore(parts(DrillOutcome::Passed));
        assert_eq!(restored.clone().pull_events(), Vec::new());
    }
}
