//! The monotonic clock of the token buckets: injectable, so the tests simulate time.

use std::time::Duration;

use futures::future::BoxFuture;

/// Time since an arbitrary origin, and a way to wait.
pub trait MonotonicClock: Send + Sync {
    /// Time elapsed since the origin of the clock.
    fn now(&self) -> Duration;
    /// Waits `duration`.
    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()>;
}

/// [`MonotonicClock`] over `tokio::time` (a paused runtime also works).
#[derive(Debug, Clone, Copy)]
pub struct TokioMonotonic {
    origin: tokio::time::Instant,
}

impl TokioMonotonic {
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: tokio::time::Instant::now(),
        }
    }
}

impl Default for TokioMonotonic {
    fn default() -> Self {
        Self::new()
    }
}

impl MonotonicClock for TokioMonotonic {
    fn now(&self) -> Duration {
        self.origin.elapsed()
    }

    fn sleep(&self, duration: Duration) -> BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}
