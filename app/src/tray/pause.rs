//! The choices of "Pausar copias ▸" (SDD §14.15): 1 h, until tomorrow (08:00 local time) or
//! until the user resumes. The quick panel offers the same ones (`features/tray/model`).

use arka_time::civil::Time;
use arka_time::{SignedDuration, Timestamp, ZonedDateTime};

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
pub fn pause_until(choice: PauseChoice, now: &ZonedDateTime) -> Option<Timestamp> {
    match choice {
        PauseChoice::UntilResumed => None,
        PauseChoice::OneHour => Some(now.timestamp() + SignedDuration::from_hours(1)),
        PauseChoice::UntilTomorrow => {
            let tomorrow = now.date().tomorrow().ok()?;
            let wall = Time::new(i8::try_from(TOMORROW_HOUR).ok()?, 0, 0, 0).ok()?;
            // A gap (DST) at 08:00 never happens in practice; take the compatible time.
            let local = tomorrow
                .to_datetime(wall)
                .to_zoned_datetime(now.time_zone().clone())
                .ok()?;
            Some(local.timestamp())
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use arka_time::TimeZone;

    use arka_time::Offset;

    use super::*;

    #[test]
    fn presets() {
        let madrid = TimeZone::fixed(Offset::from_seconds(3600).unwrap());
        let now = arka_time::parse("2026-11-27T23:30:00+01:00")
            .unwrap()
            .to_zoned_datetime(madrid);
        assert_eq!(
            pause_until(PauseChoice::OneHour, &now)
                .map(arka_time::format_rfc3339)
                .unwrap(),
            "2026-11-27T23:30:00+00:00"
        );
        assert_eq!(
            pause_until(PauseChoice::UntilTomorrow, &now)
                .map(arka_time::format_rfc3339)
                .unwrap(),
            "2026-11-28T07:00:00+00:00",
            "08:00 local time"
        );
        assert_eq!(pause_until(PauseChoice::UntilResumed, &now), None);
        let tokyo = TimeZone::fixed(Offset::from_seconds(9 * 3600).unwrap());
        let now = arka_time::utc_at(2026, 12, 31, 7, 0, 0)
            .unwrap()
            .to_zoned_datetime(tokyo);
        assert_eq!(
            pause_until(PauseChoice::UntilTomorrow, &now)
                .map(arka_time::format_rfc3339)
                .unwrap(),
            "2026-12-31T23:00:00+00:00",
            "across the year"
        );
    }
}
