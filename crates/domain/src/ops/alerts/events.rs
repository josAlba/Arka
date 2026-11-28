//! Domain events of the notification centre (SDD §10.10). They travel as
//! [`crate::DomainEvent::Alert`] and never reach the activity log (the facts that cause them
//! are already there).

use chrono::{DateTime, Utc};

use super::{AlertKind, AlertParams, AlertSubject, ResolvedBy, Severity};
use crate::shared::AlertId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AlertEvent {
    AlertRaised {
        alert_id: AlertId,
        kind: AlertKind,
        severity: Severity,
        subject: AlertSubject,
        params: AlertParams,
        occurred_at: DateTime<Utc>,
    },
    /// The same problem again while open: `count` times now, unread again.
    AlertRepeated {
        alert_id: AlertId,
        kind: AlertKind,
        severity: Severity,
        subject: AlertSubject,
        params: AlertParams,
        count: u32,
        occurred_at: DateTime<Utc>,
    },
    AlertResolved {
        alert_id: AlertId,
        kind: AlertKind,
        subject: AlertSubject,
        by: ResolvedBy,
        occurred_at: DateTime<Utc>,
    },
    /// The user read these alerts.
    AlertsRead {
        alert_ids: Vec<AlertId>,
        occurred_at: DateTime<Utc>,
    },
    /// "Limpiar resueltas" (or the 90-day purge): these resolved alerts are gone.
    AlertsCleared {
        alert_ids: Vec<AlertId>,
        occurred_at: DateTime<Utc>,
    },
}

impl AlertEvent {
    #[must_use]
    pub const fn occurred_at(&self) -> DateTime<Utc> {
        match self {
            Self::AlertRaised { occurred_at, .. }
            | Self::AlertRepeated { occurred_at, .. }
            | Self::AlertResolved { occurred_at, .. }
            | Self::AlertsRead { occurred_at, .. }
            | Self::AlertsCleared { occurred_at, .. } => *occurred_at,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::AlertRaised { .. } => "AlertRaised",
            Self::AlertRepeated { .. } => "AlertRepeated",
            Self::AlertResolved { .. } => "AlertResolved",
            Self::AlertsRead { .. } => "AlertsRead",
            Self::AlertsCleared { .. } => "AlertsCleared",
        }
    }
}
