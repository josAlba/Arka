//! Background life of the app (SDD §10.1): login item, the main window that hides instead
//! of closing, and the file manager (Finder / Explorer). The anti-sleep assertion itself is
//! held by the pipeline (`HostPowerGuard`) while runs are active.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use arka_application::background::ports::DockIcon;

use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_autostart::ManagerExt;

use crate::ipc::IpcError;

/// Label of the main window (`tauri.conf.json`).
pub const MAIN_WINDOW: &str = "main";

/// Argument of the login item: start in the menu bar (notification area on Windows),
/// without the window.
pub const HIDDEN_ARG: &str = "--hidden";

/// The app was started by the login item.
#[must_use]
pub fn started_hidden() -> bool {
    std::env::args().any(|a| a == HIDDEN_ARG)
}

/// The login-item plugin: a LaunchAgent on macOS, the `HKCU\…\Run` registry key on Windows;
/// both start the app with [`HIDDEN_ARG`].
#[must_use]
pub fn autostart_plugin<R: Runtime>() -> tauri::plugin::TauriPlugin<R> {
    tauri_plugin_autostart::init(
        tauri_plugin_autostart::MacosLauncher::LaunchAgent,
        Some(vec![HIDDEN_ARG]),
    )
}

pub fn launch_at_login<R: Runtime>(app: &AppHandle<R>) -> Result<bool, IpcError> {
    app.autolaunch()
        .is_enabled()
        .map_err(|e| IpcError::internal(format!("login item: {e}")))
}

pub fn set_launch_at_login<R: Runtime>(app: &AppHandle<R>, enabled: bool) -> Result<(), IpcError> {
    let launcher = app.autolaunch();
    let result = if enabled {
        launcher.enable()
    } else {
        launcher.disable()
    };
    result.map_err(|e| IpcError::internal(format!("login item: {e}")))?;
    tracing::info!(enabled, "login item changed");
    Ok(())
}

/// "Mostrar Arka en el Dock" is "Siempre" (SDD §14.15). Default: only while the window is
/// open.
static DOCK_ALWAYS: AtomicBool = AtomicBool::new(false);

/// Applies "Mostrar Arka en el Dock" (macOS; nothing elsewhere: the taskbar button follows the
/// window).
pub fn set_dock_icon<R: Runtime>(app: &AppHandle<R>, dock: DockIcon) {
    DOCK_ALWAYS.store(dock == DockIcon::Always, Ordering::SeqCst);
    let visible = app
        .get_webview_window(MAIN_WINDOW)
        .is_some_and(|w| w.is_visible().unwrap_or(false));
    apply_dock(app, visible);
}

/// Whether the Dock shows Arka with the main window `visible`.
#[must_use]
pub fn dock_visible(always: bool, window_visible: bool) -> bool {
    always || window_visible
}

#[cfg_attr(not(target_os = "macos"), allow(unused_variables))]
fn apply_dock<R: Runtime>(app: &AppHandle<R>, window_visible: bool) {
    #[cfg(target_os = "macos")]
    {
        let policy = if dock_visible(DOCK_ALWAYS.load(Ordering::SeqCst), window_visible) {
            tauri::ActivationPolicy::Regular
        } else {
            // No Dock icon and not in ⌘⇥: only the menu bar.
            tauri::ActivationPolicy::Accessory
        };
        if let Err(e) = app.set_activation_policy(policy) {
            tracing::debug!(error = %e, "activation policy not changed");
        }
    }
}

/// Brings the main window to the front (menu bar, Dock, second instance).
pub fn show_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        apply_dock(app, true);
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Closing the window hides it: Arka keeps running in the menu bar.
pub fn hide_main_window<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.hide();
    }
    apply_dock(app, false);
}

/// Started without the window (login item): only the icon until the settings say otherwise.
pub fn started_in_background<R: Runtime>(app: &AppHandle<R>) {
    apply_dock(app, false);
}

/// Selects `path` in the file manager (Finder, Explorer), or opens its folder if the file is
/// gone.
pub async fn reveal_in_finder(path: &Path) -> Result<(), IpcError> {
    let path = path.to_path_buf();
    tauri::async_runtime::spawn_blocking(move || reveal_blocking(&path))
        .await
        .map_err(|e| IpcError::internal(format!("reveal: {e}")))?
}

fn reveal_blocking(path: &Path) -> Result<(), IpcError> {
    let result = if path.exists() {
        tauri_plugin_opener::reveal_item_in_dir(path)
    } else if let Some(dir) = path.parent().filter(|d| d.exists()) {
        tauri_plugin_opener::open_path(dir, None::<&str>)
    } else {
        return Err(IpcError {
            code: "not_found".to_owned(),
            message_key: "errors.notFound".to_owned(),
            details: format!("{} not found", path.display()),
        });
    };
    result.map_err(|e| IpcError::internal(format!("reveal {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dock_follows_the_window_unless_always() {
        assert!(dock_visible(false, true));
        assert!(!dock_visible(false, false), "closed window: menu bar only");
        assert!(dock_visible(true, false));
        assert!(dock_visible(true, true));
    }
}
