//! File names of versions.

use chrono::{DateTime, NaiveDateTime, Utc};

/// Names versions `2026-11-26_031500.zip` (UTC, sortable). On collision it appends `_2`,
/// `_3`… (`2026-11-26_031500_2.zip`).
#[derive(Debug, Clone, Copy, Default)]
pub struct VersionNamer;

impl VersionNamer {
    pub const EXTENSION: &'static str = "zip";
    const FORMAT: &'static str = "%Y-%m-%d_%H%M%S";

    /// The stem for `created_at`: `2026-11-26_031500`.
    #[must_use]
    pub fn stem(created_at: DateTime<Utc>) -> String {
        created_at.format(Self::FORMAT).to_string()
    }

    /// A file name for `created_at` that is not in `existing` (file names in the same
    /// folder).
    #[must_use]
    pub fn name<S: AsRef<str>>(created_at: DateTime<Utc>, existing: &[S]) -> String {
        let stem = Self::stem(created_at);
        let taken = |candidate: &str| existing.iter().any(|e| e.as_ref() == candidate);
        let first = format!("{stem}.{}", Self::EXTENSION);
        if !taken(&first) {
            return first;
        }
        let mut n: u32 = 2;
        loop {
            let candidate = format!("{stem}_{n}.{}", Self::EXTENSION);
            if !taken(&candidate) {
                return candidate;
            }
            n = n.saturating_add(1);
        }
    }

    /// Reads the timestamp back from a version file name (with or without `_N` suffix).
    #[must_use]
    pub fn parse_created_at(file_name: &str) -> Option<DateTime<Utc>> {
        let stem = file_name.strip_suffix(".zip")?;
        let base = stem.get(..17)?;
        let rest = &stem[17..];
        if !(rest.is_empty()
            || rest
                .strip_prefix('_')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
        {
            return None;
        }
        NaiveDateTime::parse_from_str(base, Self::FORMAT)
            .ok()
            .map(|naive| naive.and_utc())
    }
}
