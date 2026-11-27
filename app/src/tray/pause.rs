//! The choices of "Pausar copias ▸" (SDD §14.15): 1 h, until tomorrow (08:00 local time) or
//! until the user resumes. The quick panel offers the same ones (`features/tray/model`).

use chrono::{DateTime, Duration, NaiveTime, TimeZone, Utc};

/// "Hasta mañana" ends at this local hour.
pub const TOMORROW_HOUR: u32 = 8;

/// A choice of the submenu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PauseChoice {
    OneHour,
    UntilTomorrow,
    UntilResumed,
}

/// When a pause chosen at `now` ends (`None`: until the user resumes). `now` carries the local
/// time zone: "mañana a las 08:00" is a wall-clock time.
#[must_use]
pub fn pause_until<Tz: TimeZone>(choice: PauseChoice, now: &DateTime<Tz>) -> Option<DateTime<Utc>> {
    match choice {
        PauseChoice::UntilResumed => None,
        PauseChoice::OneHour => Some(now.with_timezone(&Utc) + Duration::hours(1)),
        PauseChoice::UntilTomorrow => {
            let tomorrow = now.date_naive().succ_opt()?;
            let wall = tomorrow.and_time(NaiveTime::from_hms_opt(TOMORROW_HOUR, 0, 0)?);
            // A gap (DST) at 08:00 never happens in practice; take the earliest valid time.
            let local = now.timezone().from_local_datetime(&wall).earliest()?;
            Some(local.with_timezone(&Utc))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use chrono::FixedOffset;

    use super::*;

    #[test]
    fn presets() {
        let now = DateTime::parse_from_rfc3339("2026-11-27T23:30:00+01:00").unwrap();
        assert_eq!(
            pause_until(PauseChoice::OneHour, &now)
                .unwrap()
                .to_rfc3339(),
            "2026-11-27T23:30:00+00:00"
        );
        assert_eq!(
            pause_until(PauseChoice::UntilTomorrow, &now)
                .unwrap()
                .to_rfc3339(),
            "2026-11-28T07:00:00+00:00",
            "08:00 local time"
        );
        assert_eq!(pause_until(PauseChoice::UntilResumed, &now), None);
        let tokyo = FixedOffset::east_opt(9 * 3600).unwrap();
        let now = tokyo.with_ymd_and_hms(2026, 12, 31, 7, 0, 0).unwrap();
        assert_eq!(
            pause_until(PauseChoice::UntilTomorrow, &now)
                .unwrap()
                .to_rfc3339(),
            "2026-12-31T23:00:00+00:00",
            "across the year"
        );
    }
}
