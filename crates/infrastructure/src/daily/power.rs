//! [`PowerConditions`] of this computer (SDD §10.13) over `arka-platform` (ADR-012):
//!
//! | | macOS | Windows | others |
//! |---|---|---|---|
//! | battery | IOKit power sources | `GetSystemPowerStatus` | unknown |
//! | network cost | Network.framework (`expensive` / `constrained`) | WinRT `NetworkCostType` | unknown |
//! | Wi-Fi | CoreWLAN (needs the location permission since macOS 14) | WinRT `GetConnectedSsid` | unknown |
//! | wake | `IOPMSchedulePowerEvent` (needs administrator rights) | `SetWaitableTimer` with resume | unsupported |
//!
//! The calls block: they run in `spawn_blocking`.

use std::sync::Mutex;

use arka_application::daily::ports::{PowerCapabilities, PowerConditions, WakeError, WakeSupport};
use arka_domain::tasks::NetworkCost;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

/// What the last calls learnt (the capabilities are synchronous).
#[derive(Debug, Default)]
struct Learnt {
    battery: bool,
    ssid_read: bool,
    wake: WakeSupport,
    wake_message: Option<String>,
}

/// The adapter of this system.
#[derive(Debug, Default)]
pub struct HostPowerConditions {
    learnt: Mutex<Learnt>,
}

impl HostPowerConditions {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn learn(&self, f: impl FnOnce(&mut Learnt)) {
        f(&mut self
            .learnt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner));
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static, fallback: T) -> T {
    tokio::task::spawn_blocking(f).await.unwrap_or(fallback)
}

fn wake_error(e: arka_platform::WakeError) -> WakeError {
    match e {
        arka_platform::WakeError::NotPermitted(m) => WakeError::NotPermitted(m),
        arka_platform::WakeError::Unsupported(m) => WakeError::Unsupported(m),
        arka_platform::WakeError::Failed(m) => WakeError::Failed(m),
    }
}

#[async_trait]
impl PowerConditions for HostPowerConditions {
    async fn on_battery(&self) -> Option<bool> {
        let source = blocking(arka_platform::power_source, None).await;
        self.learn(|l| l.battery = source.is_some_and(|s| s.has_battery));
        source.and_then(|s| s.has_battery.then_some(s.on_battery))
    }

    async fn network_cost(&self) -> NetworkCost {
        match blocking(
            arka_platform::network_cost,
            arka_platform::NetworkCost::Unknown,
        )
        .await
        {
            arka_platform::NetworkCost::Unknown => NetworkCost::Unknown,
            arka_platform::NetworkCost::Unmetered => NetworkCost::Unmetered,
            arka_platform::NetworkCost::Metered => NetworkCost::Metered,
        }
    }

    async fn ssid(&self) -> Option<String> {
        let ssid = blocking(arka_platform::ssid, None).await;
        if ssid.is_some() {
            self.learn(|l| l.ssid_read = true);
        }
        ssid
    }

    async fn schedule_wake(&self, at: DateTime<Utc>) -> Result<(), WakeError> {
        let result = blocking(
            move || arka_platform::schedule_wake(at),
            Err(arka_platform::WakeError::Failed("interrupted".to_owned())),
        )
        .await
        .map_err(wake_error);
        self.learn(|l| match &result {
            Ok(()) => {
                l.wake = WakeSupport::Supported;
                l.wake_message = None;
            }
            Err(WakeError::NotPermitted(m)) => {
                l.wake = WakeSupport::NeedsPermission;
                l.wake_message = Some(m.clone());
            }
            Err(WakeError::Unsupported(m) | WakeError::Failed(m)) => {
                l.wake = WakeSupport::Unsupported;
                l.wake_message = Some(m.clone());
            }
        });
        result
    }

    async fn cancel_wake(&self) -> Result<(), WakeError> {
        blocking(arka_platform::cancel_wake, Ok(()))
            .await
            .map_err(wake_error)
    }

    fn capabilities(&self) -> PowerCapabilities {
        let l = self
            .learnt
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let supported = cfg!(any(target_os = "macos", target_os = "windows"));
        PowerCapabilities {
            battery: l.battery,
            network_cost: supported,
            ssid: l.ssid_read,
            wake: if supported {
                l.wake
            } else {
                WakeSupport::Unsupported
            },
            wake_message: if supported {
                l.wake_message.clone()
            } else {
                Some("Este sistema no permite programar el despertar".to_owned())
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reads the real system: it answers without panicking (values vary per machine).
    #[tokio::test]
    async fn the_host_answers() {
        let host = HostPowerConditions::new();
        let state = host.state().await;
        if !host.capabilities().battery {
            assert_eq!(state.on_battery, None, "no battery: never 'on battery'");
        }
        assert_eq!(host.cancel_wake().await, Ok(()));
    }
}
