//! `Alert`: something that needs attention (SDD §10.10). Small aggregate: it opens, repeats
//! while open (one more time, back to unread), is read and is resolved — by itself when the
//! problem goes away or by the user.

use chrono::{DateTime, Utc};

use super::{AlertEvent, AlertKind, AlertParams, AlertState, AlertSubject, ResolvedBy, Severity};
use crate::DomainEvent;
use crate::shared::{AlertId, DomainError};

/// See the module docs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alert {
    id: AlertId,
    kind: AlertKind,
    severity: Severity,
    subject: AlertSubject,
    params: AlertParams,
    first_at: DateTime<Utc>,
    last_at: DateTime<Utc>,
    count: u32,
    state: AlertState,
    read_at: Option<DateTime<Utc>>,
    version: u64,
    events: Vec<DomainEvent>,
}

/// The stored fields of an [`Alert`] (rehydration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlertParts {
    pub id: AlertId,
    pub kind: AlertKind,
    pub severity: Severity,
    pub subject: AlertSubject,
    pub params: AlertParams,
    pub first_at: DateTime<Utc>,
    pub last_at: DateTime<Utc>,
    pub count: u32,
    pub state: AlertState,
    pub read_at: Option<DateTime<Utc>>,
    pub version: u64,
}

impl Alert {
    /// A new open, unread alert (`AlertRaised`).
    #[must_use]
    pub fn raise(
        kind: AlertKind,
        severity: Severity,
        subject: AlertSubject,
        params: AlertParams,
        now: DateTime<Utc>,
    ) -> Self {
        let id = AlertId::new();
        let mut alert = Self {
            id,
            kind,
            severity,
            subject: subject.clone(),
            params: params.clone(),
            first_at: now,
            last_at: now,
            count: 1,
            state: AlertState::Open,
            read_at: None,
            version: 0,
            events: Vec::new(),
        };
        alert
            .events
            .push(DomainEvent::Alert(AlertEvent::AlertRaised {
                alert_id: id,
                kind,
                severity,
                subject,
                params,
                occurred_at: now,
            }));
        alert
    }

    /// Rehydrates a stored alert (no events).
    #[must_use]
    pub fn restore(parts: AlertParts) -> Self {
        Self {
            id: parts.id,
            kind: parts.kind,
            severity: parts.severity,
            subject: parts.subject,
            params: parts.params,
            first_at: parts.first_at,
            last_at: parts.last_at,
            count: parts.count.max(1),
            state: parts.state,
            read_at: parts.read_at,
            version: parts.version,
            events: Vec::new(),
        }
    }

    /// The same problem happened again while open: one more time, the latest values and
    /// severity, and unread again (`AlertRepeated`).
    pub fn repeat(
        &mut self,
        severity: Severity,
        params: AlertParams,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        if !self.is_open() {
            return Err(DomainError::InvalidTransition {
                from: "resolved",
                action: "repeat",
            });
        }
        self.count = self.count.saturating_add(1);
        self.last_at = self.last_at.max(now);
        self.severity = severity;
        self.params = params;
        self.read_at = None;
        self.events
            .push(DomainEvent::Alert(AlertEvent::AlertRepeated {
                alert_id: self.id,
                kind: self.kind,
                severity,
                subject: self.subject.clone(),
                params: self.params.clone(),
                count: self.count,
                occurred_at: now,
            }));
        Ok(())
    }

    /// Closes it (`AlertResolved`). A resolved alert stays resolved.
    pub fn resolve(&mut self, by: ResolvedBy, now: DateTime<Utc>) -> Result<(), DomainError> {
        if !self.is_open() {
            return Err(DomainError::InvalidTransition {
                from: "resolved",
                action: "resolve",
            });
        }
        self.state = AlertState::Resolved { at: now, by };
        self.events
            .push(DomainEvent::Alert(AlertEvent::AlertResolved {
                alert_id: self.id,
                kind: self.kind,
                subject: self.subject.clone(),
                by,
                occurred_at: now,
            }));
        Ok(())
    }

    /// Marks it read; `false` if it already was. No event of its own: the handler emits one
    /// `AlertsRead` for every alert it marks.
    pub fn mark_read(&mut self, now: DateTime<Utc>) -> bool {
        if self.read_at.is_some() {
            return false;
        }
        self.read_at = Some(now);
        true
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        matches!(self.state, AlertState::Open)
    }

    #[must_use]
    pub const fn id(&self) -> AlertId {
        self.id
    }

    #[must_use]
    pub const fn kind(&self) -> AlertKind {
        self.kind
    }

    #[must_use]
    pub const fn severity(&self) -> Severity {
        self.severity
    }

    #[must_use]
    pub const fn subject(&self) -> &AlertSubject {
        &self.subject
    }

    #[must_use]
    pub const fn params(&self) -> &AlertParams {
        &self.params
    }

    #[must_use]
    pub const fn first_at(&self) -> DateTime<Utc> {
        self.first_at
    }

    #[must_use]
    pub const fn last_at(&self) -> DateTime<Utc> {
        self.last_at
    }

    #[must_use]
    pub const fn count(&self) -> u32 {
        self.count
    }

    #[must_use]
    pub const fn state(&self) -> AlertState {
        self.state
    }

    #[must_use]
    pub const fn read_at(&self) -> Option<DateTime<Utc>> {
        self.read_at
    }

    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    pub const fn set_version(&mut self, version: u64) {
        self.version = version;
    }

    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::*;
    use crate::shared::{PlanId, ServerId};

    fn subject() -> AlertSubject {
        AlertSubject::Plan {
            plan: PlanId::new(),
            server: ServerId::new(),
        }
    }

    #[test]
    fn raise_repeat_read_and_resolve() {
        let t = Utc::now();
        let mut a = Alert::raise(
            AlertKind::RunFailed,
            Severity::Critical,
            subject(),
            AlertParams::from([("message".into(), "x".into())]),
            t,
        );
        assert!(matches!(
            a.pull_events().as_slice(),
            [DomainEvent::Alert(AlertEvent::AlertRaised { .. })]
        ));
        assert!(a.mark_read(t));
        assert!(!a.mark_read(t), "already read");
        a.repeat(
            Severity::Critical,
            AlertParams::from([("message".into(), "y".into())]),
            t + TimeDelta::hours(1),
        )
        .unwrap();
        assert_eq!(a.count(), 2);
        assert_eq!(a.read_at(), None, "unread again");
        assert_eq!(a.last_at(), t + TimeDelta::hours(1));
        assert_eq!(a.first_at(), t);
        assert_eq!(a.params()["message"], "y");
        assert!(matches!(
            a.pull_events().as_slice(),
            [DomainEvent::Alert(AlertEvent::AlertRepeated {
                count: 2,
                ..
            })]
        ));
        a.resolve(ResolvedBy::Auto, t + TimeDelta::hours(2))
            .unwrap();
        assert!(!a.is_open());
        assert!(a.resolve(ResolvedBy::Manual, t).is_err());
        assert!(a.repeat(Severity::Info, AlertParams::new(), t).is_err());
    }
}
