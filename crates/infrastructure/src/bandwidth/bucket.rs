//! A token bucket with a rate that changes while transfers wait on it (ADR-013: our own,
//! ~100 lines, instead of the `governor` crate).
//!
//! Capacity: one second of the rate, at least [`MIN_CAPACITY`]. It starts full (a short
//! burst) and refills continuously. A reservation takes the tokens at once and may leave the
//! bucket in debt: the caller waits the debt out (so a chunk bigger than the capacity is
//! fine, and the average rate holds).

use std::sync::{Mutex, PoisonError};
use std::time::Duration;

/// The smallest capacity (256 KiB): enough for a few chunks of 64 KiB at the lowest rates.
pub const MIN_CAPACITY: u64 = 256 * 1024;

#[derive(Debug)]
struct State {
    /// Bytes per second (`None` = unlimited).
    rate: Option<u64>,
    tokens: f64,
    last: Duration,
}

/// See the module docs.
#[derive(Debug)]
pub struct TokenBucket {
    state: Mutex<State>,
}

#[allow(clippy::cast_precision_loss)]
fn capacity(rate: u64) -> f64 {
    rate.max(MIN_CAPACITY) as f64
}

impl State {
    fn refill(&mut self, now: Duration) {
        let elapsed = now.saturating_sub(self.last);
        self.last = self.last.max(now);
        if let Some(rate) = self.rate {
            #[allow(clippy::cast_precision_loss)]
            let added = elapsed.as_secs_f64() * rate as f64;
            self.tokens = (self.tokens + added).min(capacity(rate));
        }
    }

    fn debt_wait(&self) -> Duration {
        match self.rate {
            #[allow(clippy::cast_precision_loss)]
            Some(rate) if self.tokens < 0.0 => Duration::from_secs_f64(-self.tokens / rate as f64),
            _ => Duration::ZERO,
        }
    }
}

impl TokenBucket {
    /// Full, with `rate` bytes per second (`None` = unlimited).
    #[must_use]
    pub fn new(rate: Option<u64>, now: Duration) -> Self {
        Self {
            state: Mutex::new(State {
                rate,
                tokens: rate.map_or(0.0, capacity),
                last: now,
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The rate in force.
    #[must_use]
    pub fn rate(&self) -> Option<u64> {
        self.lock().rate
    }

    /// Changes the rate now. Lifting the limit forgives the debt; a limit that appears starts
    /// with a full bucket; a lower one keeps the tokens up to its capacity.
    pub fn set_rate(&self, rate: Option<u64>, now: Duration) {
        let mut s = self.lock();
        s.refill(now);
        if s.rate == rate {
            return;
        }
        s.tokens = match (s.rate, rate) {
            (_, None) => 0.0,
            (None, Some(new)) => capacity(new),
            (Some(_), Some(new)) => s.tokens.min(capacity(new)),
        };
        s.rate = rate;
    }

    /// Takes the tokens of `bytes` and says how long to wait for them (zero without a limit).
    pub fn reserve(&self, bytes: u64, now: Duration) -> Duration {
        let mut s = self.lock();
        s.refill(now);
        if s.rate.is_none() {
            return Duration::ZERO;
        }
        #[allow(clippy::cast_precision_loss)]
        let taken = bytes as f64;
        s.tokens -= taken;
        s.debt_wait()
    }

    /// How long until the debt is paid at the current rate (zero without debt).
    pub fn wait(&self, now: Duration) -> Duration {
        let mut s = self.lock();
        s.refill(now);
        s.debt_wait()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1_000_000;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn a_full_bucket_lets_a_burst_through_then_paces() {
        let bucket = TokenBucket::new(Some(MB), Duration::ZERO);
        // One second of burst: no wait.
        assert_eq!(bucket.reserve(MB, Duration::ZERO), Duration::ZERO);
        // Then each MB waits a second.
        let wait = bucket.reserve(MB, Duration::ZERO);
        assert!((wait.as_secs_f64() - 1.0).abs() < 1e-6, "{wait:?}");
        assert_eq!(bucket.wait(secs(1.0)), Duration::ZERO);
    }

    #[test]
    fn the_sustained_rate_is_the_limit() {
        let bucket = TokenBucket::new(Some(MB), Duration::ZERO);
        let mut now = Duration::ZERO;
        let chunk = 64 * 1024;
        let mut sent = 0u64;
        // 20 MB in chunks, waiting whatever the bucket says.
        while sent < 20 * MB {
            now += bucket.reserve(chunk, now);
            sent += chunk;
        }
        // The first second is the burst: ~19 s for the rest.
        let expected = (sent - MB) as f64 / MB as f64;
        assert!(
            (now.as_secs_f64() - expected).abs() < 0.1,
            "{now:?} vs {expected}"
        );
    }

    #[test]
    fn the_capacity_has_a_floor() {
        let bucket = TokenBucket::new(Some(64 * 1024), Duration::ZERO);
        assert_eq!(bucket.reserve(MIN_CAPACITY, Duration::ZERO), Duration::ZERO);
        assert!(bucket.reserve(1, Duration::ZERO) > Duration::ZERO);
    }

    #[test]
    fn the_rate_changes_while_waiting() {
        let bucket = TokenBucket::new(Some(MB), Duration::ZERO);
        bucket.reserve(MB, Duration::ZERO);
        // 4 MB of debt: 4 s at 1 MB/s.
        let wait = bucket.reserve(4 * MB, Duration::ZERO);
        assert!((wait.as_secs_f64() - 4.0).abs() < 1e-6);
        // After 1 s the limit goes up to 3 MB/s: 3 MB of debt left, paid in 1 s.
        bucket.set_rate(Some(3 * MB), secs(1.0));
        assert!((bucket.wait(secs(1.0)).as_secs_f64() - 1.0).abs() < 1e-6);
        // Lifting the limit forgives the rest.
        bucket.set_rate(None, secs(1.5));
        assert_eq!(bucket.wait(secs(1.5)), Duration::ZERO);
        assert_eq!(bucket.reserve(100 * MB, secs(1.5)), Duration::ZERO);
        // A limit that comes back starts full.
        bucket.set_rate(Some(MB), secs(2.0));
        assert_eq!(bucket.reserve(MB, secs(2.0)), Duration::ZERO);
        assert!(bucket.reserve(MB, secs(2.0)) > Duration::ZERO);
    }

    #[test]
    fn a_lower_rate_caps_the_saved_tokens() {
        let bucket = TokenBucket::new(Some(10 * MB), Duration::ZERO);
        bucket.set_rate(Some(MB), Duration::ZERO);
        assert_eq!(bucket.reserve(MB, Duration::ZERO), Duration::ZERO);
        assert!(bucket.reserve(1024, Duration::ZERO) > Duration::ZERO);
    }

    #[test]
    fn time_going_backwards_adds_nothing() {
        let bucket = TokenBucket::new(Some(MB), secs(5.0));
        bucket.reserve(2 * MB, secs(5.0));
        let wait = bucket.wait(secs(4.0));
        assert!((wait.as_secs_f64() - 1.0).abs() < 1e-6, "{wait:?}");
    }
}
