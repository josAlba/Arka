//! Automatic updates of Arka (RF-60, SDD §16.3): state, "Buscar actualizaciones", install and
//! the preference. The work is in [`crate::updates`].

use tauri::{AppHandle, State};

use super::{AppState, IpcError, backend};
use crate::updates::{self, UpdateStatusDto};

/// The installed version, the available one and how its installation goes.
#[tauri::command]
#[specta::specta]
pub async fn get_update_status(app: AppHandle) -> Result<UpdateStatusDto, IpcError> {
    Ok(updates::status(&app))
}

/// "Buscar actualizaciones": asks GitHub now. A failed check is in `error`, not a rejection.
#[tauri::command]
#[specta::specta]
pub async fn check_for_updates(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<UpdateStatusDto, IpcError> {
    let backend = backend(&state).await?;
    updates::check(&app, &backend).await;
    Ok(updates::status(&app))
}

/// "Actualizar y reiniciar": downloads, verifies, waits for the copies and restarts. Answers
/// at once; the progress comes with `update://status`.
#[tauri::command]
#[specta::specta]
pub async fn install_update(app: AppHandle, state: State<'_, AppState>) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    tauri::async_runtime::spawn(async move {
        updates::install(&app, &backend, updates::Asked::ByUser).await;
    });
    Ok(())
}

/// Stops the download or the wait for the copies (nothing was installed yet).
#[tauri::command]
#[specta::specta]
pub async fn cancel_update(app: AppHandle) -> Result<(), IpcError> {
    updates::cancel(&app);
    Ok(())
}

/// "Instalar siempre automáticamente".
#[tauri::command]
#[specta::specta]
pub async fn set_automatic_updates(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    updates::set_automatic(&app, &backend, enabled)
        .await
        .map_err(|e| IpcError::from(arka_application::AppError::from(e)))
}

/// "Novedades": the page of the release in the browser of the system.
#[tauri::command]
#[specta::specta]
pub async fn open_release_notes(app: AppHandle) -> Result<(), IpcError> {
    tauri_plugin_opener::open_url(updates::release_url(&updates::status(&app)), None::<&str>)
        .map_err(|e| IpcError::internal(format!("cannot open the release: {e}")))
}
