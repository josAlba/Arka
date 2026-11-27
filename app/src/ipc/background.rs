//! Arka in the background (SDD §14.15, §15): the quick panel of the menu bar, the pause of the
//! scheduled copies and the window.

use arka_application::background::commands::{PauseSchedule, ResumeSchedule};
use arka_application::background::dto::TrayStatusDto;
use arka_application::background::queries::GetTrayStatus;
use arka_application::ops::dto::NotificationTargetDto;
use tauri::{AppHandle, State};

use super::{AppState, IpcError, backend};

/// `GetTrayStatus`: what the quick panel shows.
#[tauri::command]
#[specta::specta]
pub async fn get_tray_status(state: State<'_, AppState>) -> Result<TrayStatusDto, IpcError> {
    Ok(backend(&state).await?.ask(GetTrayStatus).await?)
}

/// `PauseSchedule`: no scheduled copies until `until` (RFC 3339; absent: until resumed).
#[tauri::command]
#[specta::specta]
pub async fn pause_schedule(
    app: AppHandle,
    state: State<'_, AppState>,
    until: Option<String>,
) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    backend.dispatch(PauseSchedule { until }).await?;
    backend.pause_changed();
    crate::tray::refresh(&app);
    Ok(())
}

/// `ResumeSchedule`: answers whether there was a pause.
#[tauri::command]
#[specta::specta]
pub async fn resume_schedule(app: AppHandle, state: State<'_, AppState>) -> Result<bool, IpcError> {
    let backend = backend(&state).await?;
    let resumed = backend.dispatch(ResumeSchedule).await?;
    backend.pause_changed();
    crate::tray::refresh(&app);
    Ok(resumed)
}

/// "Copiar todo ahora": `RunPlanNow` of every enabled task that is not running. Answers how
/// many were queued.
#[tauri::command]
#[specta::specta]
pub async fn run_all_plans_now(state: State<'_, AppState>) -> Result<u32, IpcError> {
    let queued = backend(&state).await?.run_all_now().await?;
    Ok(u32::try_from(queued).unwrap_or(u32::MAX))
}

/// "Abrir Arka" and "Ver": shows and focuses the main window (hiding the quick panel) and
/// opens `target` in it (`app://navigate`).
#[tauri::command]
#[specta::specta]
pub async fn open_main_window(
    app: AppHandle,
    target: Option<NotificationTargetDto>,
) -> Result<(), IpcError> {
    crate::tray::open_main_window(&app, target);
    Ok(())
}

/// The quick panel measured its content (logical pixels): it grows up to 520 px, keeping its
/// anchor under the icon.
#[tauri::command]
#[specta::specta]
pub async fn resize_tray_panel(app: AppHandle, height: f64) -> Result<(), IpcError> {
    crate::tray::resize_panel(&app, height);
    Ok(())
}

/// Closes the quick panel (Escape).
#[tauri::command]
#[specta::specta]
pub async fn hide_tray_panel(app: AppHandle) -> Result<(), IpcError> {
    crate::tray::hide_panel(&app);
    Ok(())
}

/// Arka's own "Movimiento reducido" reaches the tray icon (the wave stops after one loop).
#[tauri::command]
#[specta::specta]
pub async fn set_tray_reduced_motion(app: AppHandle, reduced: bool) -> Result<(), IpcError> {
    use tauri::Manager as _;
    if let Some(events) = app.try_state::<crate::tray::TrayEvents>() {
        events.0.set_app_reduced_motion(reduced);
    }
    Ok(())
}
