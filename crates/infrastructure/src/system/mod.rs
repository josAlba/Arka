//! System adapters: clock, sleeper, host facts and anti-sleep (macOS and Windows; Linux only
//! builds for the integration CI).

mod info;
mod power;

use std::time::Duration;

use arka_application::ports::{Clock, Sleeper};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

pub use info::{
    HostSystemInfo, MacSystemInfo, model_from_identifier, model_from_profiler, windows_name,
};
pub use power::{AwakeBackend, HostPowerGuard, KeepAwakeBackend, MacPowerGuard};

/// The real clock.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> DateTime<Utc> {
        Utc::now()
    }
}

/// `tokio::time::sleep` (retry back-off).
#[derive(Debug, Clone, Copy, Default)]
pub struct TokioSleeper;

#[async_trait]
impl Sleeper for TokioSleeper {
    async fn sleep(&self, duration: Duration) {
        tokio::time::sleep(duration).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(start_paused = true)]
    async fn clock_and_sleeper() {
        let before = SystemClock.now();
        let started = tokio::time::Instant::now();
        TokioSleeper.sleep(Duration::from_secs(30)).await;
        assert!(started.elapsed() >= Duration::from_secs(30));
        assert!(SystemClock.now() >= before);
    }
}
