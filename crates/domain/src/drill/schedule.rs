//! When a task is drilled (every 30 days by default, configurable globally and per task, or
//! off) and where a database version is really restored (the optional test server).

use arka_time::{SignedDuration, Timestamp};

use crate::shared::{DomainError, DrillId, ServerId};
use crate::tasks::DbName;

/// Days between two drills of a task by default.
pub const DEFAULT_EVERY_DAYS: u16 = 30;
/// The longest cadence.
pub const MAX_EVERY_DAYS: u16 = 365;
/// A skipped drill (destination locked, no space) is tried again after a day, not after the
/// whole cadence.
pub const SKIPPED_RETRY_HOURS: i64 = 24;

/// How often a task is drilled: every `n` days, or never.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DrillCadence(Option<u16>);

impl DrillCadence {
    /// No scheduled drills (manual ones still work).
    pub const OFF: Self = Self(None);

    /// Every `days` days (1..=365).
    ///
    /// # Errors
    /// `InvalidValue` outside 1..=365.
    pub fn every(days: u16) -> Result<Self, DomainError> {
        if (1..=MAX_EVERY_DAYS).contains(&days) {
            Ok(Self(Some(days)))
        } else {
            Err(DomainError::invalid(
                "every_days",
                format!("must be 1..={MAX_EVERY_DAYS}"),
            ))
        }
    }

    /// `None`: off.
    #[must_use]
    pub const fn days(self) -> Option<u16> {
        self.0
    }

    #[must_use]
    pub const fn is_off(self) -> bool {
        self.0.is_none()
    }
}

impl Default for DrillCadence {
    /// Every 30 days.
    fn default() -> Self {
        Self(Some(DEFAULT_EVERY_DAYS))
    }
}

/// The cadence of one task: the global one, its own, or off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PlanCadence {
    #[default]
    Inherit,
    Off,
    Every(u16),
}

impl PlanCadence {
    /// The cadence that applies with `global`.
    #[must_use]
    pub fn resolve(self, global: DrillCadence) -> DrillCadence {
        match self {
            Self::Inherit => global,
            Self::Off => DrillCadence::OFF,
            Self::Every(days) => DrillCadence::every(days).unwrap_or(global),
        }
    }

    /// Checks an own cadence.
    ///
    /// # Errors
    /// `InvalidValue` when `Every` is outside 1..=365.
    pub fn validated(self) -> Result<Self, DomainError> {
        if let Self::Every(days) = self {
            DrillCadence::every(days)?;
        }
        Ok(self)
    }
}

/// The last drill of a task, as far as the cadence is concerned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LastDrill {
    pub at: Timestamp,
    /// It tested nothing (locked, no space): tried again after a day.
    pub skipped: bool,
}

/// Whether a scheduled drill of a task is due at `now`.
#[must_use]
pub fn is_due(cadence: DrillCadence, last: Option<LastDrill>, now: Timestamp) -> bool {
    let Some(days) = cadence.days() else {
        return false;
    };
    last.is_none_or(|last| {
        let wait = if last.skipped {
            SignedDuration::from_hours(SKIPPED_RETRY_HOURS)
                .min(SignedDuration::from_hours(24 * (i64::from(days))))
        } else {
            SignedDuration::from_hours(24 * (i64::from(days)))
        };
        now - last.at >= wait
    })
}

/// Where the database versions of a task are really restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum TestServerChoice {
    /// The global test server.
    #[default]
    Inherit,
    /// Never: only the SQLite conversion.
    None,
    Server(ServerId),
}

impl TestServerChoice {
    /// The test server that applies with the global one.
    #[must_use]
    pub const fn resolve(self, global: Option<ServerId>) -> Option<ServerId> {
        match self {
            Self::Inherit => global,
            Self::None => None,
            Self::Server(id) => Some(id),
        }
    }
}

/// A test server is never the server the task copies (the drill never touches the
/// original database).
///
/// # Errors
/// `InvalidValue` when they are the same server.
pub fn check_test_server(test: ServerId, source: ServerId) -> Result<(), DomainError> {
    if test == source {
        return Err(DomainError::invalid(
            "test_server",
            "the test server cannot be the server of the task",
        ));
    }
    Ok(())
}

/// The temporary database of a drill on the test server: `arka_drill_<12 hex>` (the
/// random tail of its id).
///
/// # Errors
/// Never in practice: 23 safe characters are always a valid name.
pub fn drill_database(id: DrillId) -> Result<DbName, DomainError> {
    let hex = id.as_uuid().simple().to_string();
    let tail = &hex[hex.len().saturating_sub(12)..];
    DbName::new(format!("arka_drill_{tail}"))
}

/// Whether a database name is one a drill creates (the start-up purge drops only those).
#[must_use]
pub fn is_drill_database(name: &str) -> bool {
    name.strip_prefix("arka_drill_")
        .is_some_and(|t| t.len() == 12 && t.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(day: i64) -> Timestamp {
        arka_time::from_unix_seconds(1_800_000_000 + day * 86_400).unwrap()
    }

    #[test]
    fn the_cadence_is_thirty_days_by_default() {
        let cadence = DrillCadence::default();
        assert_eq!(cadence.days(), Some(30));
        assert!(is_due(cadence, None, at(0)));
        let last = Some(LastDrill {
            at: at(0),
            skipped: false,
        });
        assert!(!is_due(cadence, last, at(29)));
        assert!(is_due(cadence, last, at(30)));
    }

    #[test]
    fn a_skipped_drill_is_retried_after_a_day() {
        let last = Some(LastDrill {
            at: at(0),
            skipped: true,
        });
        let cadence = DrillCadence::default();
        assert!(!is_due(
            cadence,
            last,
            at(0) + SignedDuration::from_hours(23)
        ));
        assert!(is_due(cadence, last, at(1)));
    }

    #[test]
    fn off_is_never_due_and_plans_inherit_or_override() {
        assert!(!is_due(DrillCadence::OFF, None, at(0)));
        let global = DrillCadence::every(7).unwrap();
        assert_eq!(PlanCadence::Inherit.resolve(global), global);
        assert_eq!(PlanCadence::Off.resolve(global), DrillCadence::OFF);
        assert_eq!(PlanCadence::Every(3).resolve(global).days(), Some(3));
        assert_eq!(
            PlanCadence::Every(3).resolve(DrillCadence::OFF).days(),
            Some(3)
        );
        assert!(DrillCadence::every(0).is_err());
        assert!(DrillCadence::every(366).is_err());
        assert!(PlanCadence::Every(0).validated().is_err());
    }

    #[test]
    fn test_servers_resolve_and_never_are_the_source() {
        let global = ServerId::new();
        let own = ServerId::new();
        assert_eq!(
            TestServerChoice::Inherit.resolve(Some(global)),
            Some(global)
        );
        assert_eq!(TestServerChoice::None.resolve(Some(global)), None);
        assert_eq!(TestServerChoice::Server(own).resolve(None), Some(own));
        assert!(check_test_server(own, own).is_err());
        assert!(check_test_server(own, global).is_ok());
    }

    #[test]
    fn drill_databases_are_recognisable() {
        let name = drill_database(DrillId::new()).unwrap();
        assert!(name.as_str().starts_with("arka_drill_"));
        assert_eq!(name.as_str().len(), 23);
        assert!(is_drill_database(name.as_str()));
        assert!(!is_drill_database("shop"));
        assert!(!is_drill_database("arka_drill_shop"));
    }
}
