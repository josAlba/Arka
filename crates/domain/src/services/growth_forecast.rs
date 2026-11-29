//! `GrowthForecast` (SDD §9.3 `GetStorageGrowth`, §10.9): at the current pace, when does a
//! destination fill up? Pure: the daily sizes of what Arka keeps there and the free space.
//!
//! The pace is the least-squares slope of the daily sizes (bytes per day). Retention keeps
//! the size flat once it reaches its number of versions, so a flat or shrinking series has
//! no forecast. Too little history (fewer than [`MIN_DAYS`] days with data) has none either:
//! one big first copy is not a trend.

use chrono::{DateTime, Duration, Utc};

use crate::shared::ByteSize;

/// Days with data needed for a forecast.
pub const MIN_DAYS: usize = 7;
/// A forecast further than this is not one ("más de 5 años").
pub const MAX_DAYS: f64 = 5.0 * 365.0;

/// What the history says.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Forecast {
    /// Bytes added per day at the current pace (negative: it shrinks).
    pub bytes_per_day: f64,
    /// Days until the free space runs out (`None`: it does not grow, or not within
    /// [`MAX_DAYS`]).
    pub days_until_full: Option<u32>,
}

impl Forecast {
    /// The day it fills up, from `now`.
    #[must_use]
    pub fn full_at(&self, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
        self.days_until_full
            .map(|d| now + Duration::days(i64::from(d)))
    }
}

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct GrowthForecast;

impl GrowthForecast {
    /// `points`: (day, total bytes kept that day), one per day, oldest first. `free`: the free
    /// space of the destination now (`None`: unknown, only the pace is computed).
    #[must_use]
    pub fn estimate(
        points: &[(DateTime<Utc>, ByteSize)],
        free: Option<ByteSize>,
    ) -> Option<Forecast> {
        // The days before the first copy are not history.
        let first = points.iter().position(|(_, b)| b.bytes() > 0)?;
        let data = &points[first..];
        if data.len() < MIN_DAYS {
            return None;
        }
        let origin = data[0].0;
        #[allow(clippy::cast_precision_loss)]
        let xs: Vec<f64> = data
            .iter()
            .map(|(at, _)| (*at - origin).num_seconds() as f64 / 86_400.0)
            .collect();
        #[allow(clippy::cast_precision_loss)]
        let ys: Vec<f64> = data.iter().map(|(_, b)| b.bytes() as f64).collect();
        #[allow(clippy::cast_precision_loss)]
        let n = xs.len() as f64;
        let (mx, my) = (xs.iter().sum::<f64>() / n, ys.iter().sum::<f64>() / n);
        let (mut sxy, mut sxx) = (0.0, 0.0);
        for (x, y) in xs.iter().zip(&ys) {
            sxy += (x - mx) * (y - my);
            sxx += (x - mx) * (x - mx);
        }
        if sxx <= f64::EPSILON {
            return None;
        }
        let slope = sxy / sxx;
        #[allow(clippy::cast_precision_loss)]
        let days_until_full = free.and_then(|free| {
            if slope <= 1.0 {
                return None;
            }
            let days = free.bytes() as f64 / slope;
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            (days <= MAX_DAYS).then(|| days.ceil() as u32)
        });
        Some(Forecast {
            bytes_per_day: slope,
            days_until_full,
        })
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    fn series(sizes: &[u64]) -> Vec<(DateTime<Utc>, ByteSize)> {
        let start = Utc.with_ymd_and_hms(2026, 11, 1, 0, 0, 0).unwrap();
        sizes
            .iter()
            .enumerate()
            .map(|(i, b)| {
                (
                    start + Duration::days(i64::try_from(i).unwrap()),
                    ByteSize::new(*b),
                )
            })
            .collect()
    }

    const GB: u64 = 1_000_000_000;

    #[test]
    fn a_steady_growth_gives_the_day_it_fills_up() {
        let points = series(&(0..30).map(|d| 10 * GB + d * GB).collect::<Vec<_>>());
        let f = GrowthForecast::estimate(&points, Some(ByteSize::new(120 * GB))).unwrap();
        assert!((f.bytes_per_day - GB as f64).abs() < 1.0);
        assert_eq!(f.days_until_full, Some(120));
        let now = Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap();
        assert_eq!(
            f.full_at(now),
            Some(Utc.with_ymd_and_hms(2027, 3, 31, 0, 0, 0).unwrap())
        );
    }

    #[test]
    fn flat_or_shrinking_history_never_fills_up() {
        let flat = series(&[5 * GB; 20]);
        assert_eq!(
            GrowthForecast::estimate(&flat, Some(ByteSize::new(GB)))
                .unwrap()
                .days_until_full,
            None
        );
        let shrinking = series(&(0..20).map(|d| 50 * GB - d * GB).collect::<Vec<_>>());
        let f = GrowthForecast::estimate(&shrinking, Some(ByteSize::new(GB))).unwrap();
        assert!(f.bytes_per_day < 0.0);
        assert_eq!(f.days_until_full, None);
    }

    #[test]
    fn too_little_history_or_unknown_space_has_no_date() {
        // Empty days before the first copy do not count.
        let mut sizes = vec![0; 30];
        sizes.extend([GB, 2 * GB, 3 * GB]);
        assert!(GrowthForecast::estimate(&series(&sizes), Some(ByteSize::new(GB))).is_none());
        assert!(GrowthForecast::estimate(&[], None).is_none());
        let growing = series(&(1..=10).map(|d| d * GB).collect::<Vec<_>>());
        let f = GrowthForecast::estimate(&growing, None).unwrap();
        assert!(f.bytes_per_day > 0.0);
        assert_eq!(f.days_until_full, None);
        // A forecast beyond five years is none.
        let slow = series(&(0..10).map(|d| GB + d * 10).collect::<Vec<_>>());
        assert_eq!(
            GrowthForecast::estimate(&slow, Some(ByteSize::new(1000 * GB)))
                .unwrap()
                .days_until_full,
            None
        );
    }
}
