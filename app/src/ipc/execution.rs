//! Runs.

use arka_application::commands::{CancelRun, RunPlanNow};
use arka_application::dto::{FinishedRunDto, RunDetailDto};
use arka_application::queries::{GetRunDetail, ListRunOutcomes};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `RunPlanNow` (manual trigger). Resolves with the new run id. Fails with `already_running`,
/// `plan_disabled` or `server_offline`.
#[tauri::command]
#[specta::specta]
pub async fn run_plan_now(state: State<'_, AppState>, plan_id: String) -> Result<String, IpcError> {
    let command = RunPlanNow {
        plan_id,
        trigger: None,
    };
    Ok(backend(&state).await?.dispatch(command).await?.to_string())
}

/// `CancelRun`.
#[tauri::command]
#[specta::specta]
pub async fn cancel_run(state: State<'_, AppState>, run_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CancelRun { run_id })
        .await?)
}

/// `GetRunDetail`: phases (Gantt) of a run.
#[tauri::command]
#[specta::specta]
pub async fn get_run_detail(
    state: State<'_, AppState>,
    run_id: String,
) -> Result<RunDetailDto, IpcError> {
    Ok(backend(&state).await?.ask(GetRunDetail { run_id }).await?)
}

/// `ListRunOutcomes`: how the runs ended since `from` (heatmap of the registry).
#[tauri::command]
#[specta::specta]
pub async fn list_run_outcomes(
    state: State<'_, AppState>,
    input: ListRunOutcomes,
) -> Result<Vec<FinishedRunDto>, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}
