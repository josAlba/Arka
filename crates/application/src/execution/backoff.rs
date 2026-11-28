//! Retry back-off: `base · 2ⁿ` capped, plus a deterministic jitter (SDD §10.3).

use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use arka_domain::shared::RunId;

/// Delay before retrying a transient failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BackoffPolicy {
    /// Delay after the first failed attempt.
    pub base: Duration,
    /// Upper bound of the exponential part.
    pub max: Duration,
    /// Extra random-looking delay, as a percentage of the exponential part (0..=100).
    pub jitter_percent: u8,
}

impl Default for BackoffPolicy {
    /// 30 s, 1 min, 2 min… up to 15 min, +0–20 % jitter.
    fn default() -> Self {
        Self {
            base: Duration::from_secs(30),
            max: Duration::from_secs(15 * 60),
            jitter_percent: 20,
        }
    }
}

impl BackoffPolicy {
    /// Delay before the attempt that follows `failed_attempt` (1-based). The jitter is derived
    /// from the run id, so concurrent runs do not retry in lockstep and tests are repeatable.
    #[must_use]
    pub fn delay(&self, run: RunId, failed_attempt: u8) -> Duration {
        let exponent = u32::from(failed_attempt.saturating_sub(1)).min(20);
        let exponential = self.base.saturating_mul(1u32 << exponent).min(self.max);
        let mut hasher = DefaultHasher::new();
        (run, failed_attempt).hash(&mut hasher);
        let permille = hasher.finish() % 1001;
        let jitter_ms = exponential
            .as_millis()
            .saturating_mul(u128::from(self.jitter_percent))
            * u128::from(permille)
            / 100_000;
        exponential + Duration::from_millis(u64::try_from(jitter_ms).unwrap_or(u64::MAX))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grows_exponentially_with_bounded_jitter() {
        let policy = BackoffPolicy::default();
        let run = RunId::new();
        let secs = |a| policy.delay(run, a).as_secs_f64();
        assert!((30.0..=36.0).contains(&secs(1)));
        assert!((60.0..=72.0).contains(&secs(2)));
        assert!((120.0..=144.0).contains(&secs(3)));
        assert!(secs(10) <= 15.0 * 60.0 * 1.2);
        assert_eq!(policy.delay(run, 2), policy.delay(run, 2), "deterministic");
        let none = BackoffPolicy {
            jitter_percent: 0,
            ..policy
        };
        assert_eq!(none.delay(run, 1), Duration::from_secs(30));
    }
}
