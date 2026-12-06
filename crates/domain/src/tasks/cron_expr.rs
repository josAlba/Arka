//! Cron expressions (5 fields, minute resolution).

use std::fmt;
use std::hash::{Hash, Hasher};

use arka_time::{SignedDuration, TimeZone, ZonedDateTime};
use croner::Cron;
use croner::parser::{CronParser, Seconds, Year};

use crate::shared::DomainError;

/// A standard 5-field cron expression (`15 3 * * *`) validated with `croner`.
///
/// Invariant: two consecutive fires are never closer than [`CronExpr::MIN_GAP`]. The check
/// walks real occurrences from reference dates that cover month, leap-day and year
/// boundaries, so gaps created across days (e.g. `58,0 23,0 * * *`) are also caught.
#[derive(Debug, Clone)]
pub struct CronExpr {
    expr: String,
    cron: Box<Cron>,
}

impl CronExpr {
    /// Minimum separation between two fires.
    pub const MIN_GAP: SignedDuration = SignedDuration::from_secs(5 * 60);
    /// Occurrences inspected from each reference date when checking the minimum gap.
    const SAMPLES_PER_REFERENCE: usize = 600;

    pub fn new(expr: impl AsRef<str>) -> Result<Self, DomainError> {
        let expr = expr
            .as_ref()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let cron = CronParser::builder()
            .seconds(Seconds::Disallowed)
            .year(Year::Disallowed)
            // croner 4+ rejects `0/15` (it wants `0-59/15`); the UI and v0.4.0 accept it, so
            // the schedules already stored keep loading.
            .sloppy_ranges(true)
            .build()
            .parse(&expr)
            .map_err(|e| DomainError::invalid("cron", format!("'{expr}': {e}")))?;
        let parsed = Self {
            expr,
            cron: Box::new(cron),
        };
        parsed.check_min_gap()?;
        Ok(parsed)
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.expr
    }

    /// First fire strictly after `after`, evaluated in the time zone of `after`.
    #[must_use]
    pub fn next_after(&self, after: &ZonedDateTime) -> Option<ZonedDateTime> {
        self.cron.find_next_occurrence(after, false).ok()
    }

    /// Latest fire at or before `at`, evaluated in the time zone of `at`.
    #[must_use]
    pub fn previous_at_or_before(&self, at: &ZonedDateTime) -> Option<ZonedDateTime> {
        self.cron.find_previous_occurrence(at, true).ok()
    }

    fn check_min_gap(&self) -> Result<(), DomainError> {
        let references = [
            (2024, 12, 30), // year boundary
            (2025, 2, 26),  // end of a non-leap February
            (2028, 2, 27),  // leap day
            (2025, 6, 29),  // end of a 30-day month
            (2025, 7, 30),  // end of a 31-day month
        ];
        let utc = TimeZone::UTC;
        let mut fired = false;
        for (y, m, d) in references {
            let Some(mut previous) = arka_time::utc_at(y, m, d, 0, 0, 0) else {
                continue;
            };
            previous -= SignedDuration::from_secs(1);
            let mut first = true;
            for _ in 0..Self::SAMPLES_PER_REFERENCE {
                let Some(next) = self.next_after(&previous.to_zoned_datetime(utc.clone())) else {
                    break;
                };
                fired = true;
                let next = next.timestamp();
                let gap = next - previous;
                if !first && gap < Self::MIN_GAP {
                    return Err(DomainError::ScheduleTooFrequent {
                        gap_secs: gap.as_secs(),
                        min_secs: Self::MIN_GAP.as_secs(),
                    });
                }
                first = false;
                previous = next;
            }
        }
        if fired {
            Ok(())
        } else {
            Err(DomainError::invalid(
                "cron",
                format!("'{}' never fires", self.expr),
            ))
        }
    }
}

impl PartialEq for CronExpr {
    fn eq(&self, other: &Self) -> bool {
        self.expr == other.expr
    }
}

impl Eq for CronExpr {}

impl Hash for CronExpr {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.expr.hash(state);
    }
}

impl fmt::Display for CronExpr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.expr)
    }
}

impl TryFrom<&str> for CronExpr {
    type Error = DomainError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_from_a_single_value_still_parses() {
        // Stored by v0.4.0 (croner 3): `N/M` means `N-max/M`.
        let cron = CronExpr::new("0/15 * * * *").unwrap();
        assert_eq!(cron.as_str(), "0/15 * * * *");
        CronExpr::new("5/30 2 * * *").unwrap();
    }

    #[test]
    fn valid_expressions() {
        for expr in [
            "15 3 * * *",
            "*/5 * * * *",
            "0 */6 * * 1-5",
            "0 0 1 * *",
            "@daily",
        ] {
            assert!(CronExpr::new(expr).is_ok(), "{expr} should be valid");
        }
        assert_eq!(
            CronExpr::new("  15  3 * * * ").unwrap().as_str(),
            "15 3 * * *"
        );
    }

    #[test]
    fn invalid_expressions() {
        for expr in [
            "",
            "nope",
            "61 * * * *",
            "* * * *",
            "0 0 0 * * *",
            "0 0 30 2 *",
        ] {
            assert!(
                matches!(CronExpr::new(expr), Err(DomainError::InvalidValue { .. })),
                "{expr} should be invalid"
            );
        }
    }

    #[test]
    fn too_frequent_expressions() {
        for expr in ["* * * * *", "*/4 * * * *", "0,3 * * * *", "58,0 23,0 * * *"] {
            let result = CronExpr::new(expr);
            assert!(
                matches!(result, Err(DomainError::ScheduleTooFrequent { .. })),
                "{expr} should be too frequent: {result:?}"
            );
        }
        let year_wrap = CronExpr::new("58,0 23,0 31,1 12,1 *");
        assert!(matches!(
            year_wrap,
            Err(DomainError::ScheduleTooFrequent { gap_secs: 120, .. })
        ));
    }

    #[test]
    fn next_and_previous() {
        let cron = CronExpr::new("15 3 * * *").unwrap();
        let at = arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap();
        let zoned = at.to_zoned_datetime(TimeZone::UTC);
        assert_eq!(
            cron.next_after(&zoned).map(|t| t.timestamp()),
            Some(arka_time::utc_at(2026, 11, 27, 3, 15, 0).unwrap())
        );
        assert_eq!(
            cron.previous_at_or_before(&zoned).map(|t| t.timestamp()),
            Some(at)
        );
    }
}
