//! When a plan runs.

use std::time::Duration;

use super::CronExpr;
use crate::shared::DomainError;

/// When a backup plan runs.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub enum Schedule {
    /// Only on demand.
    #[default]
    Manual,
    Cron(CronExpr),
    Interval(ScheduleInterval),
}

impl Schedule {
    #[must_use]
    pub const fn is_manual(&self) -> bool {
        matches!(self, Self::Manual)
    }
}

/// Fixed interval between fires, at least 5 minutes (same floor as [`CronExpr::MIN_GAP`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ScheduleInterval(Duration);

impl ScheduleInterval {
    pub const MIN: Duration = Duration::from_secs(5 * 60);

    pub fn new(every: Duration) -> Result<Self, DomainError> {
        if every < Self::MIN {
            return Err(DomainError::ScheduleTooFrequent {
                gap_secs: i64::try_from(every.as_secs()).unwrap_or(i64::MAX),
                min_secs: 300,
            });
        }
        if every.subsec_nanos() != 0 {
            return Err(DomainError::invalid(
                "interval",
                "must be a whole number of seconds",
            ));
        }
        Ok(Self(every))
    }

    #[must_use]
    pub const fn get(self) -> Duration {
        self.0
    }
}

impl TryFrom<Duration> for ScheduleInterval {
    type Error = DomainError;

    fn try_from(value: Duration) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interval_has_a_floor() {
        assert!(ScheduleInterval::new(Duration::from_secs(299)).is_err());
        assert!(ScheduleInterval::new(Duration::from_millis(300_500)).is_err());
        assert!(ScheduleInterval::new(Duration::from_secs(300)).is_ok());
    }
}
