//! Column codecs: dates, ids, integers and error mapping.

use std::str::FromStr;

use arka_application::ports::RepoError;
use arka_time::Timestamp;

/// `sqlx::Error` → `RepoError::Backend`.
pub(crate) fn db_err(error: sqlx::Error) -> RepoError {
    RepoError::Backend(error.to_string())
}

/// Like [`db_err`], but a UNIQUE / PRIMARY KEY violation becomes a `Conflict`.
pub(crate) fn conflict_or_backend(
    error: sqlx::Error,
    entity: &'static str,
    id: impl ToString,
) -> RepoError {
    if let sqlx::Error::Database(db) = &error
        && db.is_unique_violation()
    {
        return RepoError::Conflict {
            entity,
            id: id.to_string(),
        };
    }
    db_err(error)
}

/// A stored value that cannot be decoded.
pub(crate) fn corrupt(what: impl std::fmt::Display) -> RepoError {
    RepoError::Backend(format!("corrupt data in arka.db: {what}"))
}

pub(crate) fn json_err(error: serde_json::Error) -> RepoError {
    corrupt(error)
}

pub(crate) fn to_json<T: serde::Serialize>(value: &T) -> Result<String, RepoError> {
    serde_json::to_string(value).map_err(|e| RepoError::Backend(format!("cannot encode: {e}")))
}

pub(crate) fn from_json<T: serde::de::DeserializeOwned>(raw: &str) -> Result<T, RepoError> {
    serde_json::from_str(raw).map_err(json_err)
}

/// Fixed-width UTC timestamp (nanoseconds) that sorts lexically.
pub(crate) fn ts(at: Timestamp) -> String {
    arka_time::format_nanos(at)
}

pub(crate) fn opt_ts(at: Option<Timestamp>) -> Option<String> {
    at.map(ts)
}

pub(crate) fn parse_ts(raw: &str) -> Result<Timestamp, RepoError> {
    arka_time::parse(raw).map_err(|e| corrupt(format!("date '{raw}': {e}")))
}

pub(crate) fn parse_opt_ts(raw: Option<&str>) -> Result<Option<Timestamp>, RepoError> {
    raw.map(parse_ts).transpose()
}

/// Ids (`ServerId`, `PlanId`, …) and other `FromStr` values.
pub(crate) fn parse<T: FromStr>(raw: &str) -> Result<T, RepoError>
where
    T::Err: std::fmt::Display,
{
    raw.parse::<T>()
        .map_err(|e| corrupt(format!("'{raw}': {e}")))
}

/// Domain validation of a stored value.
pub(crate) fn valid<T>(result: Result<T, arka_domain::DomainError>) -> Result<T, RepoError> {
    result.map_err(corrupt)
}

/// `u64` → SQLite INTEGER.
pub(crate) fn int(value: u64) -> Result<i64, RepoError> {
    i64::try_from(value).map_err(|_| RepoError::Backend(format!("{value} does not fit in i64")))
}

/// SQLite INTEGER → `u64` (negative values are corrupt).
pub(crate) fn uint(value: i64) -> Result<u64, RepoError> {
    u64::try_from(value).map_err(|_| corrupt(format!("negative integer {value}")))
}

pub(crate) fn u32_of(value: i64) -> Result<u32, RepoError> {
    u32::try_from(value).map_err(|_| corrupt(format!("{value} out of range")))
}

pub(crate) fn u8_of(value: i64) -> Result<u8, RepoError> {
    u8::try_from(value).map_err(|_| corrupt(format!("{value} out of range")))
}

/// Case-insensitive key of a name (Unicode lowercase, like the in-memory fakes).
pub(crate) fn name_key(name: &str) -> String {
    name.to_lowercase()
}

#[cfg(test)]
mod tests {

    use arka_time::SignedDuration;

    use super::*;

    #[test]
    fn timestamps_roundtrip_and_sort() {
        let a = arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap();
        let b = a + SignedDuration::from_nanos(1_500);
        assert_eq!(parse_ts(&ts(a)).unwrap(), a);
        assert_eq!(parse_ts(&ts(b)).unwrap(), b);
        assert!(ts(a) < ts(b));
        assert_eq!(ts(a), "2026-11-26T03:15:00.000000000Z");
    }
}
