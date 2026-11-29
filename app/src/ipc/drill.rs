//! Restore drills (SDD §10.11): "Probar restauración", the status, the history
//! and the settings (schedule and test server).

use arka_application::drill::commands::{
    CancelDrill, SetPlanDrill, StartDrill, UpdateDrillSettings,
};
use arka_application::drill::dto::{DrillDto, DrillSettingsDto, DrillStatusDto};
use arka_application::drill::queries::{GetDrillSettings, GetDrillStatus, ListDrills};
use arka_application::dto::Page;
use tauri::State;

use super::{AppState, IpcError, backend};

/// `StartDrill`: "Probar restauración" on a version. Answers the id of the drill.
#[tauri::command]
#[specta::specta]
pub async fn start_drill(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(StartDrill { version_id })
        .await?)
}

/// `CancelDrill`.
#[tauri::command]
#[specta::specta]
pub async fn cancel_drill(state: State<'_, AppState>, drill_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CancelDrill { drill_id })
        .await?)
}

/// `GetDrillStatus`: the drills queued and running.
#[tauri::command]
#[specta::specta]
pub async fn get_drill_status(state: State<'_, AppState>) -> Result<DrillStatusDto, IpcError> {
    Ok(backend(&state).await?.ask(GetDrillStatus {}).await?)
}

/// `ListDrills`: the history of a task or a version.
#[tauri::command]
#[specta::specta]
pub async fn list_drills(
    state: State<'_, AppState>,
    query: ListDrills,
) -> Result<Page<DrillDto>, IpcError> {
    Ok(backend(&state).await?.ask(query).await?)
}

/// `GetDrillSettings`: Ajustes → Prueba de restauración.
#[tauri::command]
#[specta::specta]
pub async fn get_drill_settings(state: State<'_, AppState>) -> Result<DrillSettingsDto, IpcError> {
    Ok(backend(&state).await?.ask(GetDrillSettings {}).await?)
}

/// `UpdateDrillSettings`.
#[tauri::command]
#[specta::specta]
pub async fn update_drill_settings(
    state: State<'_, AppState>,
    input: UpdateDrillSettings,
) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    backend.dispatch(input).await?;
    backend.drill_settings_changed();
    Ok(())
}

/// `SetPlanDrill`: the cadence and test server of one task.
#[tauri::command]
#[specta::specta]
pub async fn set_plan_drill(
    state: State<'_, AppState>,
    input: SetPlanDrill,
) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    backend.dispatch(input).await?;
    backend.drill_settings_changed();
    Ok(())
}
