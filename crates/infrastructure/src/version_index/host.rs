//! The computer that makes the copies, as the index records it (`host` table).

use arka_application::ports::{IndexHost, SystemInfo};

/// Version of the operating system: `ProductVersion` of macOS, `VERSION_ID` of Linux.
#[must_use]
pub fn os_version() -> Option<String> {
    let (file, key) = if cfg!(target_os = "macos") {
        (
            "/System/Library/CoreServices/SystemVersion.plist",
            "<key>ProductVersion</key>",
        )
    } else if cfg!(target_os = "linux") {
        ("/etc/os-release", "VERSION_ID=")
    } else {
        return None;
    };
    let text = std::fs::read_to_string(file).ok()?;
    let after = text.split_once(key)?.1;
    let value = if cfg!(target_os = "macos") {
        after.split_once("<string>")?.1.split_once("</string>")?.0
    } else {
        after.lines().next()?.trim_matches('"')
    };
    Some(value.trim().to_owned()).filter(|v| !v.is_empty())
}

/// The `host` row of the indexes this computer writes.
#[must_use]
pub fn index_host(system: &dyn SystemInfo) -> IndexHost {
    IndexHost {
        name: system.host_name(),
        os: std::env::consts::OS.to_owned(),
        os_version: os_version(),
        model: Some(format!("{:?}", system.model())),
    }
}
