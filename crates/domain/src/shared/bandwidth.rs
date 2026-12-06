//! Bandwidth limits (ADR-013 §10, SDD §10.17): a pure policy of upload and download rates,
//! with optional time windows in local time.

use arka_time::CivilDateTime;
use arka_time::Weekday;
use arka_time::civil::Time;

use super::DomainError;

/// A rate in bytes per second, at least 64 KB/s (below that, transfers time out).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RateLimit(u64);

impl RateLimit {
    /// 64 KB/s (10³ bytes per second, like the rest of the UI).
    pub const MIN_BYTES_PER_SEC: u64 = 64_000;

    pub fn new(bytes_per_sec: u64) -> Result<Self, DomainError> {
        if bytes_per_sec < Self::MIN_BYTES_PER_SEC {
            return Err(DomainError::invalid(
                "rate_limit",
                "must be at least 64 KB/s",
            ));
        }
        Ok(Self(bytes_per_sec))
    }

    #[must_use]
    pub const fn bytes_per_sec(self) -> u64 {
        self.0
    }
}

impl TryFrom<u64> for RateLimit {
    type Error = DomainError;

    fn try_from(value: u64) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// A non-empty set of days of the week.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DaySet(u8);

impl DaySet {
    /// Monday to Sunday.
    pub const EVERY_DAY: Self = Self(0b111_1111);
    /// Monday to Friday.
    pub const WEEKDAYS: Self = Self(0b001_1111);

    /// From a bit mask (bit 0 = Monday … bit 6 = Sunday).
    pub fn from_mask(mask: u8) -> Result<Self, DomainError> {
        if mask == 0 || mask > 0b111_1111 {
            return Err(DomainError::invalid(
                "days",
                "pick at least one day of the week",
            ));
        }
        Ok(Self(mask))
    }

    pub fn from_days(days: impl IntoIterator<Item = Weekday>) -> Result<Self, DomainError> {
        let mask = days.into_iter().fold(0u8, |m, d| m | 1 << (d as i8 - 1));
        Self::from_mask(mask)
    }

    #[must_use]
    pub const fn mask(self) -> u8 {
        self.0
    }

    #[must_use]
    pub const fn contains(self, day: Weekday) -> bool {
        self.0 & (1 << (day as i8 - 1)) != 0
    }

    /// The days, Monday first.
    pub fn iter(self) -> impl Iterator<Item = Weekday> {
        [
            Weekday::Monday,
            Weekday::Tuesday,
            Weekday::Wednesday,
            Weekday::Thursday,
            Weekday::Friday,
            Weekday::Saturday,
            Weekday::Sunday,
        ]
        .into_iter()
        .filter(move |d| self.contains(*d))
    }
}

/// A rule of the time windows: on `days`, from `from` to `to` (local time; `to < from`
/// crosses midnight, and the part after midnight belongs to the day it started), these
/// limits replace the base ones (`None` = no limit in that direction).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BandwidthWindow {
    days: DaySet,
    from: Time,
    to: Time,
    upload: Option<RateLimit>,
    download: Option<RateLimit>,
}

impl BandwidthWindow {
    /// `from != to` (an empty or a 24 h window is not a window).
    pub fn new(
        days: DaySet,
        from: Time,
        to: Time,
        upload: Option<RateLimit>,
        download: Option<RateLimit>,
    ) -> Result<Self, DomainError> {
        if from == to {
            return Err(DomainError::invalid(
                "bandwidth_window",
                "the window must start and end at different times",
            ));
        }
        Ok(Self {
            days,
            from,
            to,
            upload,
            download,
        })
    }

    #[must_use]
    pub const fn days(&self) -> DaySet {
        self.days
    }

    #[must_use]
    pub const fn from(&self) -> Time {
        self.from
    }

    #[must_use]
    pub const fn to(&self) -> Time {
        self.to
    }

    #[must_use]
    pub const fn upload(&self) -> Option<RateLimit> {
        self.upload
    }

    #[must_use]
    pub const fn download(&self) -> Option<RateLimit> {
        self.download
    }

    /// Whether the window covers this local time.
    #[must_use]
    pub fn contains(&self, at: CivilDateTime) -> bool {
        let (day, time) = (at.weekday(), at.time());
        if self.from < self.to {
            self.days.contains(day) && self.from <= time && time < self.to
        } else {
            (self.days.contains(day) && time >= self.from)
                || (self.days.contains(day.previous()) && time < self.to)
        }
    }
}

/// The limits in force at a moment (`None` = no limit).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct BandwidthLimits {
    pub upload: Option<RateLimit>,
    pub download: Option<RateLimit>,
}

impl BandwidthLimits {
    /// The most restrictive of both, direction by direction (every scope applies at once).
    #[must_use]
    pub fn strictest(self, other: Self) -> Self {
        let min = |a: Option<RateLimit>, b: Option<RateLimit>| match (a, b) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        Self {
            upload: min(self.upload, other.upload),
            download: min(self.download, other.download),
        }
    }
}

/// At most this many windows in a policy.
pub const MAX_BANDWIDTH_WINDOWS: usize = 16;

/// Upload and download limits of a scope (general, a destination or a server) and its time
/// windows. The first window that covers a moment wins; outside every window, the base
/// limits apply.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct BandwidthPolicy {
    upload: Option<RateLimit>,
    download: Option<RateLimit>,
    windows: Vec<BandwidthWindow>,
}

impl BandwidthPolicy {
    /// No limit at any time.
    pub const UNLIMITED: Self = Self {
        upload: None,
        download: None,
        windows: Vec::new(),
    };

    /// At most [`MAX_BANDWIDTH_WINDOWS`] windows.
    pub fn new(
        upload: Option<RateLimit>,
        download: Option<RateLimit>,
        windows: Vec<BandwidthWindow>,
    ) -> Result<Self, DomainError> {
        if windows.len() > MAX_BANDWIDTH_WINDOWS {
            return Err(DomainError::invalid(
                "bandwidth_windows",
                format!("at most {MAX_BANDWIDTH_WINDOWS} windows"),
            ));
        }
        Ok(Self {
            upload,
            download,
            windows,
        })
    }

    #[must_use]
    pub const fn upload(&self) -> Option<RateLimit> {
        self.upload
    }

    #[must_use]
    pub const fn download(&self) -> Option<RateLimit> {
        self.download
    }

    #[must_use]
    pub fn windows(&self) -> &[BandwidthWindow] {
        &self.windows
    }

    /// No limit in any direction and no window: the same as no policy.
    #[must_use]
    pub fn is_unlimited(&self) -> bool {
        self.upload.is_none()
            && self.download.is_none()
            && self
                .windows
                .iter()
                .all(|w| w.upload.is_none() && w.download.is_none())
    }

    /// The limits in force at this local time.
    #[must_use]
    pub fn limits_at(&self, at: CivilDateTime) -> BandwidthLimits {
        self.windows.iter().find(|w| w.contains(at)).map_or(
            BandwidthLimits {
                upload: self.upload,
                download: self.download,
            },
            |w| BandwidthLimits {
                upload: w.upload,
                download: w.download,
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use arka_time::civil::Date;

    use super::*;

    /// Day 1 = Monday 2026-11-30 … day 7 = Sunday.
    fn at(day: u64, h: u32, m: u32) -> CivilDateTime {
        Date::new(2026, 11, 30)
            .unwrap()
            .checked_add(arka_time::Span::new().days(i64::try_from(day - 1).unwrap()))
            .unwrap()
            .at(i8::try_from(h).unwrap(), i8::try_from(m).unwrap(), 0, 0)
    }

    fn t(h: u32, m: u32) -> Time {
        Time::new(i8::try_from(h).unwrap(), i8::try_from(m).unwrap(), 0, 0).unwrap()
    }

    fn mb(n: u64) -> RateLimit {
        RateLimit::new(n * 1_000_000).unwrap()
    }

    #[test]
    fn rate_limit_has_a_minimum() {
        assert!(RateLimit::new(64_000 - 1).is_err());
        assert!(RateLimit::new(64_000).is_ok());
    }

    #[test]
    fn days_and_windows_validate() {
        assert!(DaySet::from_mask(0).is_err());
        assert!(DaySet::from_mask(0x80).is_err());
        let d = DaySet::from_days([Weekday::Saturday, Weekday::Sunday]).unwrap();
        assert_eq!(
            d.iter().collect::<Vec<_>>(),
            vec![Weekday::Saturday, Weekday::Sunday]
        );
        assert!(BandwidthWindow::new(DaySet::EVERY_DAY, t(9, 0), t(9, 0), None, None).is_err());
        let many = vec![
            BandwidthWindow::new(DaySet::EVERY_DAY, t(1, 0), t(2, 0), None, None)
                .unwrap();
            17
        ];
        assert!(BandwidthPolicy::new(None, None, many).is_err());
    }

    #[test]
    fn office_hours_limit_the_upload() {
        let office =
            BandwidthWindow::new(DaySet::WEEKDAYS, t(9, 0), t(18, 0), Some(mb(2)), None).unwrap();
        let policy = BandwidthPolicy::new(None, None, vec![office]).unwrap();
        assert!(!policy.is_unlimited());
        assert_eq!(policy.limits_at(at(1, 8, 59)).upload, None);
        assert_eq!(policy.limits_at(at(1, 9, 0)).upload, Some(mb(2)));
        assert_eq!(policy.limits_at(at(1, 17, 59)).upload, Some(mb(2)));
        assert_eq!(policy.limits_at(at(1, 18, 0)).upload, None);
        // Saturday: no window.
        assert_eq!(policy.limits_at(at(6, 10, 0)).upload, None);
    }

    #[test]
    fn a_window_across_midnight_belongs_to_the_day_it_starts() {
        let friday_night = BandwidthWindow::new(
            DaySet::from_days([Weekday::Friday]).unwrap(),
            t(22, 0),
            t(6, 0),
            None,
            Some(mb(1)),
        )
        .unwrap();
        let policy = BandwidthPolicy::new(Some(mb(10)), None, vec![friday_night]).unwrap();
        // Friday 23:00 and Saturday 05:59 are in; Saturday 22:30 and Friday 05:00 are not.
        assert_eq!(policy.limits_at(at(5, 23, 0)).download, Some(mb(1)));
        assert_eq!(policy.limits_at(at(6, 5, 59)).download, Some(mb(1)));
        assert_eq!(policy.limits_at(at(6, 22, 30)).download, None);
        assert_eq!(policy.limits_at(at(5, 5, 0)).upload, Some(mb(10)));
        assert_eq!(policy.limits_at(at(6, 6, 0)).upload, Some(mb(10)));
    }

    #[test]
    fn the_strictest_limit_wins() {
        let a = BandwidthLimits {
            upload: Some(mb(2)),
            download: None,
        };
        let b = BandwidthLimits {
            upload: Some(mb(5)),
            download: Some(mb(3)),
        };
        assert_eq!(
            a.strictest(b),
            BandwidthLimits {
                upload: Some(mb(2)),
                download: Some(mb(3))
            }
        );
        assert!(BandwidthPolicy::UNLIMITED.is_unlimited());
    }
}
