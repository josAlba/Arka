//! macOS: IOKit power sources and wake events, Network.framework path costs and CoreWLAN.

use std::ffi::{CStr, c_char, c_void};
use std::sync::mpsc;
use std::time::Duration;

use chrono::{DateTime, Utc};

use crate::{MountInfo, NetworkCost, PowerSource, WakeError};

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDateRef = *const c_void;

const UTF8: u32 = 0x0800_0100;
/// Seconds between 1970-01-01 and 2001-01-01 (the epoch of `CFAbsoluteTime`).
const CF_EPOCH: i64 = 978_307_200;
const IO_RETURN_SUCCESS: i32 = 0;
/// `kIOReturnNotPrivileged` (0xE00002C1).
const IO_RETURN_NOT_PRIVILEGED: i32 = 0xE000_02C1_u32.cast_signed();
/// The id of Arka's wake events (so only ours are cancelled).
const WAKE_ID: &str = "com.arka.backup";

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFArrayGetCount(array: CFArrayRef) -> isize;
    fn CFStringCreateWithBytes(
        alloc: *const c_void,
        bytes: *const u8,
        len: isize,
        encoding: u32,
        external: u8,
    ) -> CFStringRef;
    fn CFStringGetCString(s: CFStringRef, buf: *mut c_char, size: isize, encoding: u32) -> u8;
    fn CFDateCreate(alloc: *const c_void, at: f64) -> CFDateRef;
}

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOPSCopyPowerSourcesInfo() -> CFTypeRef;
    fn IOPSCopyPowerSourcesList(blob: CFTypeRef) -> CFArrayRef;
    fn IOPSGetProvidingPowerSourceType(snapshot: CFTypeRef) -> CFStringRef;
    fn IOPMSchedulePowerEvent(when: CFDateRef, id: CFStringRef, kind: CFStringRef) -> i32;
    fn IOPMCancelScheduledPowerEvent(when: CFDateRef, id: CFStringRef, kind: CFStringRef) -> i32;
}

#[link(name = "Network", kind = "framework")]
unsafe extern "C" {
    fn nw_path_monitor_create() -> *mut c_void;
    fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
    fn nw_path_monitor_set_update_handler(
        monitor: *mut c_void,
        handler: &block2::Block<dyn Fn(*mut c_void)>,
    );
    fn nw_path_monitor_start(monitor: *mut c_void);
    fn nw_path_monitor_cancel(monitor: *mut c_void);
    fn nw_path_get_status(path: *mut c_void) -> i32;
    fn nw_path_is_expensive(path: *mut c_void) -> bool;
    fn nw_path_is_constrained(path: *mut c_void) -> bool;
    fn nw_release(object: *mut c_void);
}

unsafe extern "C" {
    fn dispatch_queue_create(label: *const c_char, attr: *const c_void) -> *mut c_void;
    fn dispatch_release(object: *mut c_void);
}

#[link(name = "CoreWLAN", kind = "framework")]
unsafe extern "C" {}

/// The mount table via `getfsstat` (no subprocess): the cheap reader of the volume watcher.
pub(crate) fn mount_table() -> Option<Vec<MountInfo>> {
    // SAFETY: a null buffer with a zero size only asks for the number of mounted file systems.
    let count = unsafe { libc::getfsstat(std::ptr::null_mut(), 0, libc::MNT_NOWAIT) };
    if count <= 0 {
        return None;
    }
    let mut entries: Vec<libc::statfs> = (0..count)
        // SAFETY: `statfs` is a C plain-old-data struct; all-zero is a valid value for it and
        // `getfsstat` writes every returned element before it is read.
        .map(|_| unsafe { std::mem::zeroed() })
        .collect();
    let bytes = i32::try_from(std::mem::size_of_val(entries.as_slice())).ok()?;
    // SAFETY: the buffer holds `count` elements of `statfs` and `bytes` is its exact size.
    let written = unsafe { libc::getfsstat(entries.as_mut_ptr(), bytes, libc::MNT_NOWAIT) };
    if written <= 0 {
        return None;
    }
    entries.truncate(written as usize);
    Some(
        entries
            .into_iter()
            .map(|entry| MountInfo {
                device: c_field(&entry.f_mntfromname),
                mount_point: c_field(&entry.f_mntonname),
                fs_type: c_field(&entry.f_fstypename),
                read_only: entry.f_flags & libc::MNT_RDONLY as u32 != 0,
            })
            .collect(),
    )
}

/// A NUL-terminated C string field (macOS paths are UTF-8 bytes).
fn c_field(raw: &[std::os::raw::c_char]) -> String {
    let bytes: Vec<u8> = raw
        .iter()
        .take_while(|&&ch| ch != 0)
        .map(|&ch| ch as u8)
        .collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

/// An owned Core Foundation object (released on drop).
struct Owned(CFTypeRef);

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: created by a Copy/Create function, released once.
            unsafe { CFRelease(self.0) };
        }
    }
}

fn cf_string(text: &str) -> Owned {
    let len = isize::try_from(text.len()).unwrap_or(0);
    // SAFETY: valid UTF-8 bytes of `len` bytes; the result is owned.
    Owned(unsafe { CFStringCreateWithBytes(std::ptr::null(), text.as_ptr(), len, UTF8, 0) })
}

fn rust_string(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let mut buf = [0 as c_char; 256];
    // SAFETY: `buf` has 256 bytes; the call writes a NUL-terminated string.
    let ok = unsafe { CFStringGetCString(s, buf.as_mut_ptr(), 256, UTF8) };
    if ok == 0 {
        return None;
    }
    // SAFETY: NUL-terminated by `CFStringGetCString`.
    Some(
        unsafe { CStr::from_ptr(buf.as_ptr()) }
            .to_string_lossy()
            .into_owned(),
    )
}

/// `(has a battery, on battery)`.
pub(crate) fn power_source() -> Option<PowerSource> {
    // SAFETY: Copy rule: the blob is owned and released.
    let blob = Owned(unsafe { IOPSCopyPowerSourcesInfo() });
    if blob.0.is_null() {
        return None;
    }
    // SAFETY: `blob` is a valid snapshot; Copy rule: the list is owned.
    let list = Owned(unsafe { IOPSCopyPowerSourcesList(blob.0) });
    // SAFETY: `list` is a valid CFArray when not null.
    let has_battery = !list.0.is_null() && unsafe { CFArrayGetCount(list.0) } > 0;
    // SAFETY: Get rule: the string belongs to `blob`, alive here.
    let providing = rust_string(unsafe { IOPSGetProvidingPowerSourceType(blob.0) })?;
    Some(PowerSource {
        has_battery,
        on_battery: providing == "Battery Power",
    })
}

/// The cost of the current path, from a one-shot path monitor.
pub(crate) fn network_cost() -> NetworkCost {
    let (tx, rx) = mpsc::sync_channel::<(i32, bool, bool)>(1);
    let handler = block2::RcBlock::new(move |path: *mut c_void| {
        if path.is_null() {
            return;
        }
        // SAFETY: `path` is valid during the handler.
        let reading = unsafe {
            (
                nw_path_get_status(path),
                nw_path_is_expensive(path),
                nw_path_is_constrained(path),
            )
        };
        let _ = tx.try_send(reading);
    });
    // SAFETY: the monitor and the queue are created here and released below, after the
    // monitor is cancelled (the handler is copied by the framework).
    unsafe {
        let monitor = nw_path_monitor_create();
        if monitor.is_null() {
            return NetworkCost::Unknown;
        }
        let queue = dispatch_queue_create(c"com.arka.network-cost".as_ptr(), std::ptr::null());
        nw_path_monitor_set_queue(monitor, queue);
        nw_path_monitor_set_update_handler(monitor, &handler);
        nw_path_monitor_start(monitor);
        let reading = rx.recv_timeout(Duration::from_secs(2)).ok();
        nw_path_monitor_cancel(monitor);
        nw_release(monitor);
        if !queue.is_null() {
            dispatch_release(queue);
        }
        match reading {
            // 1 = nw_path_status_satisfied.
            Some((1, expensive, constrained)) if expensive || constrained => NetworkCost::Metered,
            Some((1, _, _)) => NetworkCost::Unmetered,
            _ => NetworkCost::Unknown,
        }
    }
}

/// The Wi-Fi network (`None` without Wi-Fi or without the location permission).
pub(crate) fn ssid() -> Option<String> {
    use objc2::msg_send;
    use objc2::runtime::{AnyClass, AnyObject};
    objc2::rc::autoreleasepool(|_| {
        let class = AnyClass::get(c"CWWiFiClient")?;
        // SAFETY: documented CoreWLAN selectors; nil answers are handled.
        unsafe {
            let client: *mut AnyObject = msg_send![class, sharedWiFiClient];
            if client.is_null() {
                return None;
            }
            let interface: *mut AnyObject = msg_send![client, interface];
            if interface.is_null() {
                return None;
            }
            let ssid: *mut AnyObject = msg_send![interface, ssid];
            if ssid.is_null() {
                return None;
            }
            let utf8: *const c_char = msg_send![ssid, UTF8String];
            if utf8.is_null() {
                return None;
            }
            Some(CStr::from_ptr(utf8).to_string_lossy().into_owned())
        }
    })
}

fn cf_date(at: DateTime<Utc>) -> Owned {
    #[allow(clippy::cast_precision_loss)]
    let seconds = (at.timestamp() - CF_EPOCH) as f64;
    // SAFETY: owned result.
    Owned(unsafe { CFDateCreate(std::ptr::null(), seconds) })
}

/// The last wake-up Arka scheduled (to cancel it).
static LAST_WAKE: std::sync::Mutex<Option<DateTime<Utc>>> = std::sync::Mutex::new(None);

pub(crate) fn schedule_wake(at: DateTime<Utc>) -> Result<(), WakeError> {
    let _ = cancel_wake();
    let (date, id, kind) = (cf_date(at), cf_string(WAKE_ID), cf_string("wake"));
    // SAFETY: valid CF objects alive for the call.
    let code = unsafe { IOPMSchedulePowerEvent(date.0, id.0, kind.0) };
    match code {
        IO_RETURN_SUCCESS => {
            *LAST_WAKE
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(at);
            Ok(())
        }
        IO_RETURN_NOT_PRIVILEGED => Err(WakeError::NotPermitted(
            "macOS solo deja programar el despertar con permisos de administrador \
             (sudo pmset repeat wake …)"
                .to_owned(),
        )),
        other => Err(WakeError::Failed(format!(
            "IOPMSchedulePowerEvent: {other:#x}"
        ))),
    }
}

pub(crate) fn cancel_wake() -> Result<(), WakeError> {
    let Some(at) = LAST_WAKE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
    else {
        return Ok(());
    };
    let (date, id, kind) = (cf_date(at), cf_string(WAKE_ID), cf_string("wake"));
    // SAFETY: valid CF objects alive for the call.
    let code = unsafe { IOPMCancelScheduledPowerEvent(date.0, id.0, kind.0) };
    if code == IO_RETURN_SUCCESS {
        Ok(())
    } else {
        Err(WakeError::Failed(format!(
            "IOPMCancelScheduledPowerEvent: {code:#x}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_and_dates_round_trip() {
        let s = cf_string("Arka · copia");
        assert_eq!(rust_string(s.0).as_deref(), Some("Arka · copia"));
        assert!(!cf_date(Utc::now()).0.is_null());
        // Reads the machine: no panic, a sensible answer.
        let _ = power_source();
        let _ = network_cost();
        let _ = ssid();
    }
}
