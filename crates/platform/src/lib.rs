//! FFI with the operating system (ADR-012): the power source, the cost of the network and the
//! Wi-Fi network, the wake-up timer (SDD §10.13) and the volume snapshots of Windows (VSS,
//! SDD §11.7). The only crate of the workspace where `unsafe` is allowed; it exposes plain,
//! safe functions with primitive types, and the infrastructure adapts them to its ports.
//!
//! Every function answers on every system: what a system cannot do is `None`, `Unknown` or
//! an `Unsupported` error.

#[cfg(target_os = "macos")]
mod macos;
pub mod vss;
#[cfg(target_os = "windows")]
mod windows;

use chrono::{DateTime, Utc};

/// One entry of the mount table (the same shape on every system).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountInfo {
    pub device: String,
    pub mount_point: String,
    pub fs_type: String,
    pub read_only: bool,
}

/// The mount table read without starting a process (`getfsstat` on macOS).
/// `None` where the platform has no cheap equivalent (the caller keeps its own reader).
#[must_use]
pub fn mount_table() -> Option<Vec<MountInfo>> {
    #[cfg(target_os = "macos")]
    return macos::mount_table();
    #[cfg(not(target_os = "macos"))]
    None
}

/// The power source of this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PowerSource {
    /// It has an internal battery (a laptop).
    pub has_battery: bool,
    /// It is running on that battery now.
    pub on_battery: bool,
}

/// How the current network is billed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NetworkCost {
    #[default]
    Unknown,
    Unmetered,
    /// Metered, roaming, over its limit, constrained (Low Data Mode) or "expensive".
    Metered,
}

/// Why the computer cannot be woken up.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WakeError {
    #[error("not permitted: {0}")]
    NotPermitted(String),
    #[error("unsupported: {0}")]
    Unsupported(String),
    #[error("failed: {0}")]
    Failed(String),
}

/// The power source (`None`: unknown). Blocking: call it off the async runtime.
#[must_use]
pub fn power_source() -> Option<PowerSource> {
    #[cfg(target_os = "macos")]
    return macos::power_source();
    #[cfg(target_os = "windows")]
    return windows::power_source();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    None
}

/// The cost of the network in use. Blocking (up to 2 s on macOS).
#[must_use]
pub fn network_cost() -> NetworkCost {
    #[cfg(target_os = "macos")]
    return macos::network_cost();
    #[cfg(target_os = "windows")]
    return windows::network_cost();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    NetworkCost::Unknown
}

/// The Wi-Fi network in use (`None`: wired, no Wi-Fi, or not allowed to read it).
#[must_use]
pub fn ssid() -> Option<String> {
    #[cfg(target_os = "macos")]
    return macos::ssid();
    #[cfg(target_os = "windows")]
    return windows::ssid();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    None
}

/// Wakes the computer at `at`, replacing the previous wake-up of Arka.
pub fn schedule_wake(at: DateTime<Utc>) -> Result<(), WakeError> {
    #[cfg(target_os = "macos")]
    return macos::schedule_wake(at);
    #[cfg(target_os = "windows")]
    return windows::schedule_wake(at);
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = at;
        Err(WakeError::Unsupported(
            "este sistema no permite programar el despertar".to_owned(),
        ))
    }
}

/// Cancels the wake-up of Arka, if any.
pub fn cancel_wake() -> Result<(), WakeError> {
    #[cfg(target_os = "macos")]
    return macos::cancel_wake();
    #[cfg(target_os = "windows")]
    return windows::cancel_wake();
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    Ok(())
}
