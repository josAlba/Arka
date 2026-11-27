//! Windows: `GetSystemPowerStatus`, the WinRT connection profile (cost and Wi-Fi) and a
//! waitable timer with resume for the wake-up.

use std::sync::Mutex;

use chrono::{DateTime, Utc};
use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
use windows::Win32::Foundation::{CloseHandle, ERROR_NOT_SUPPORTED, GetLastError, HANDLE};
use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
use windows::Win32::System::Threading::{
    CREATE_WAITABLE_TIMER_MANUAL_RESET, CancelWaitableTimer, CreateWaitableTimerExW,
    SetWaitableTimer, TIMER_ALL_ACCESS,
};

use crate::{NetworkCost, PowerSource, WakeError};

/// `BatteryFlag` value: no system battery.
const NO_BATTERY: u8 = 128;
/// 100 ns intervals between 1601-01-01 and 1970-01-01.
const FILETIME_UNIX_OFFSET: i64 = 116_444_736_000_000_000;

pub(crate) fn power_source() -> Option<PowerSource> {
    let mut status = SYSTEM_POWER_STATUS::default();
    // SAFETY: `status` is a valid out pointer for the call.
    unsafe { GetSystemPowerStatus(&mut status) }.ok()?;
    let has_battery = status.BatteryFlag != NO_BATTERY && status.BatteryFlag != 255;
    match status.ACLineStatus {
        0 => Some(PowerSource {
            has_battery,
            on_battery: true,
        }),
        1 => Some(PowerSource {
            has_battery,
            on_battery: false,
        }),
        _ => None,
    }
}

pub(crate) fn network_cost() -> NetworkCost {
    let read = || -> windows::core::Result<NetworkCost> {
        let profile = NetworkInformation::GetInternetConnectionProfile()?;
        let cost = profile.GetConnectionCost()?;
        let kind = cost.NetworkCostType()?;
        let metered = kind == NetworkCostType::Fixed
            || kind == NetworkCostType::Variable
            || cost.Roaming()?
            || cost.OverDataLimit()?;
        Ok(if kind == NetworkCostType::Unknown && !metered {
            NetworkCost::Unknown
        } else if metered {
            NetworkCost::Metered
        } else {
            NetworkCost::Unmetered
        })
    };
    read().unwrap_or(NetworkCost::Unknown)
}

pub(crate) fn ssid() -> Option<String> {
    let profile = NetworkInformation::GetInternetConnectionProfile().ok()?;
    if !profile.IsWlanConnectionProfile().ok()? {
        return None;
    }
    let details = profile.WlanConnectionProfileDetails().ok()?;
    let ssid = details.GetConnectedSsid().ok()?.to_string();
    (!ssid.is_empty()).then_some(ssid)
}

/// The timer must stay open until it fires: it lives here between calls.
struct Timer(HANDLE);

// SAFETY: a kernel handle may be used and closed from any thread.
unsafe impl Send for Timer {}

impl Drop for Timer {
    fn drop(&mut self) {
        // SAFETY: the handle was created by `CreateWaitableTimerExW` and is closed once.
        unsafe {
            let _ = CancelWaitableTimer(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

static TIMER: Mutex<Option<Timer>> = Mutex::new(None);

/// A `FILETIME` (absolute, positive) for `at`.
fn filetime(at: DateTime<Utc>) -> i64 {
    at.timestamp() * 10_000_000 + FILETIME_UNIX_OFFSET
}

pub(crate) fn schedule_wake(at: DateTime<Utc>) -> Result<(), WakeError> {
    let mut slot = TIMER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    *slot = None;
    // SAFETY: no name, default security; the handle is owned by `Timer`.
    let handle = unsafe {
        CreateWaitableTimerExW(
            None,
            None,
            CREATE_WAITABLE_TIMER_MANUAL_RESET,
            TIMER_ALL_ACCESS.0,
        )
    }
    .map_err(|e| WakeError::Failed(e.to_string()))?;
    let timer = Timer(handle);
    let due = filetime(at);
    // SAFETY: valid handle and due time; resume = true wakes the system.
    let set = unsafe { SetWaitableTimer(timer.0, &due, 0, None, None, true) };
    set.map_err(|e| WakeError::Failed(e.to_string()))?;
    // "If the system does not support resume, the call succeeds but GetLastError returns
    // ERROR_NOT_SUPPORTED" (also when the power plan disallows wake timers).
    // SAFETY: reads the last error of this thread.
    if unsafe { GetLastError() } == ERROR_NOT_SUPPORTED {
        return Err(WakeError::Unsupported(
            "Windows no permite los temporizadores de reactivación (plan de energía)".to_owned(),
        ));
    }
    *slot = Some(timer);
    Ok(())
}

pub(crate) fn cancel_wake() -> Result<(), WakeError> {
    *TIMER
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filetimes() {
        let epoch = DateTime::<Utc>::from_timestamp(0, 0).unwrap_or_default();
        assert_eq!(filetime(epoch), FILETIME_UNIX_OFFSET);
    }
}
