//! Date and time types of Arka, on top of [`jiff`].
//!
//! The domain only sees [`Timestamp`] (an instant in UTC) and the civil types
//! ([`Date`], [`Time`] and [`CivilDateTime`]); the time zone is injected by the
//! caller. This crate also centralises the RFC 3339 formats that Arka persists,
//! so a migration never changes the shape of a stored date.

use jiff::civil::Date;

pub use jiff::civil;
pub use jiff::civil::{DateTime as CivilDateTime, Weekday};
pub use jiff::tz::{Offset, TimeZone};
pub use jiff::{SignedDuration, Span, Timestamp, ZonedDateTime};

/// The UTC wall time `y-m-d h:m:s` as an instant, or `None` if it does not exist.
#[must_use]
pub fn utc_at<Y, M, D, H, Mi, S>(
    year: Y,
    month: M,
    day: D,
    hour: H,
    minute: Mi,
    second: S,
) -> Option<Timestamp>
where
    Y: TryInto<i16>,
    M: TryInto<i8>,
    D: TryInto<i8>,
    H: TryInto<i8>,
    Mi: TryInto<i8>,
    S: TryInto<i8>,
{
    let datetime = Date::new(
        year.try_into().ok()?,
        month.try_into().ok()?,
        day.try_into().ok()?,
    )
    .ok()?
    .at(
        hour.try_into().ok()?,
        minute.try_into().ok()?,
        second.try_into().ok()?,
        0,
    );
    civil_to_timestamp(datetime)
}

/// A civil datetime interpreted as UTC (the old `NaiveDateTime::and_utc`).
#[must_use]
pub fn civil_to_timestamp(datetime: CivilDateTime) -> Option<Timestamp> {
    datetime
        .to_zoned_datetime(TimeZone::UTC)
        .ok()
        .map(|z| z.timestamp())
}

/// An instant as a civil UTC datetime.
#[must_use]
pub fn timestamp_to_civil(at: Timestamp) -> CivilDateTime {
    at.to_zoned_datetime(TimeZone::UTC).datetime()
}

/// An instant as a civil UTC date.
#[must_use]
pub fn timestamp_to_date(at: Timestamp) -> Date {
    at.to_zoned_datetime(TimeZone::UTC).date()
}

/// `2026-11-26T03:15:00Z` (second precision), the format of the DTOs and the
/// repository marker files.
#[must_use]
pub fn format_secs(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// `2026-11-26T03:15:00.000Z` (millisecond precision).
#[must_use]
pub fn format_millis(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// `2026-11-26T03:15:00.000000000Z` (nanosecond precision), the fixed-width
/// format the SQLite columns sort lexically.
#[must_use]
pub fn format_nanos(at: Timestamp) -> String {
    at.strftime("%Y-%m-%dT%H:%M:%S%.9fZ").to_string()
}

/// RFC 3339 in UTC with the same shape `chrono` used to write: `+00:00` as the
/// offset and 0, 3, 6 or 9 fractional digits depending on the instant.
#[must_use]
pub fn format_rfc3339(at: Timestamp) -> String {
    let base = at.strftime("%Y-%m-%dT%H:%M:%S").to_string();
    let nanos = at.subsec_nanosecond();
    match nanos {
        0 => format!("{base}+00:00"),
        n if n % 1_000_000 == 0 => format!("{base}.{:03}+00:00", n / 1_000_000),
        n if n % 1_000 == 0 => format!("{base}.{:06}+00:00", n / 1_000),
        n => format!("{base}.{n:09}+00:00"),
    }
}

/// Parses an RFC 3339 (or ISO 8601) instant, including the old persisted values
/// with nine fractional digits.
pub fn parse(raw: &str) -> Result<Timestamp, jiff::Error> {
    raw.parse()
}

/// `Timestamp::from_second`, without the error type.
#[must_use]
pub fn from_unix_seconds(seconds: i64) -> Option<Timestamp> {
    Timestamp::from_second(seconds).ok()
}

/// `Timestamp::from_millisecond`, without the error type.
#[must_use]
pub fn from_unix_millis(millis: i64) -> Option<Timestamp> {
    Timestamp::from_millisecond(millis).ok()
}

/// An instant from whole seconds and an additional nanosecond adjustment.
#[must_use]
pub fn from_unix(seconds: i64, nanos: i32) -> Option<Timestamp> {
    let nanos = i128::from(seconds).checked_mul(1_000_000_000)? + i128::from(nanos);
    Timestamp::from_nanosecond(nanos).ok()
}

/// Whole seconds since the Unix epoch.
#[must_use]
pub fn unix_seconds(at: Timestamp) -> i64 {
    at.as_second()
}

/// Whole milliseconds since the Unix epoch.
#[must_use]
pub fn unix_millis(at: Timestamp) -> i64 {
    at.as_millisecond()
}

/// A [`std::time::Duration`] as an exact signed duration.
#[must_use]
pub fn signed_from_std(duration: std::time::Duration) -> SignedDuration {
    let secs = i64::try_from(duration.as_secs()).unwrap_or(i64::MAX);
    SignedDuration::new(secs, i32::try_from(duration.subsec_nanos()).unwrap_or(0))
}

/// An exact duration as a [`std::time::Duration`], or `None` when it is negative.
#[must_use]
pub fn std_from_signed(duration: SignedDuration) -> Option<std::time::Duration> {
    let secs = u64::try_from(duration.as_secs()).ok()?;
    let nanos = u32::try_from(duration.subsec_nanos()).ok()?;
    Some(std::time::Duration::new(secs, nanos))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn at() -> Timestamp {
        utc_at(2026, 11, 26, 3, 15, 0).unwrap()
    }

    #[test]
    fn formats_keep_the_persisted_shapes() {
        assert_eq!(format_secs(at()), "2026-11-26T03:15:00Z");
        assert_eq!(format_millis(at()), "2026-11-26T03:15:00.000Z");
        assert_eq!(format_nanos(at()), "2026-11-26T03:15:00.000000000Z");
        assert_eq!(format_rfc3339(at()), "2026-11-26T03:15:00+00:00");
    }

    #[test]
    fn parses_old_and_new_values() {
        for raw in [
            "2026-11-26T03:15:00Z",
            "2026-11-26T03:15:00.000000000Z",
            "2026-11-26T04:15:00+01:00",
        ] {
            assert_eq!(parse(raw).unwrap(), at(), "{raw}");
        }
    }

    #[test]
    fn civil_round_trip() {
        assert_eq!(timestamp_to_civil(at()).to_string(), "2026-11-26T03:15:00");
        assert_eq!(timestamp_to_date(at()).to_string(), "2026-11-26");
        assert_eq!(civil_to_timestamp(timestamp_to_civil(at())), Some(at()));
    }
}
