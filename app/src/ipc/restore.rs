//! Restores (SDD §14.9): the wizard, starting and cancelling a restore, the history and the
//! detail.

use arka_application::commands::{CancelRestore, StartRestore};
use arka_application::dto::{
    Page, RestoreDetailDto, RestorePlanDto, RestorePreviewDto, RestoreSummaryDto,
    VersionContentsDto,
};
use arka_application::queries::{
    GetRestoreDetail, GetRestorePlan, GetVersionContents, ListRestores, PreviewRestore,
};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `GetRestorePlan`: the lanes of a server (one per resource) with their versions and the
/// version picked in each at `at` (now when absent). Step "Cuándo".
#[tauri::command]
#[specta::specta]
pub async fn get_restore_plan(
    state: State<'_, AppState>,
    input: GetRestorePlan,
) -> Result<RestorePlanDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `GetVersionContents`: the tables of a dump, or one folder of a files version.
#[tauri::command]
#[specta::specta]
pub async fn get_version_contents(
    state: State<'_, AppState>,
    input: GetVersionContents,
) -> Result<VersionContentsDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `PreviewRestore`: problems, conflicts and what would be written. Step "Resumen".
#[tauri::command]
#[specta::specta]
pub async fn preview_restore(
    state: State<'_, AppState>,
    input: PreviewRestore,
) -> Result<RestorePreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `StartRestore`. Resolves with the restore id; the progress arrives as
/// `restore://progress` and `restore://state`.
#[tauri::command]
#[specta::specta]
pub async fn start_restore(
    state: State<'_, AppState>,
    input: StartRestore,
) -> Result<String, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?.to_string())
}

/// `CancelRestore`.
#[tauri::command]
#[specta::specta]
pub async fn cancel_restore(
    state: State<'_, AppState>,
    restore_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CancelRestore { restore_id })
        .await?)
}

/// `ListRestores`: the history, newest first.
#[tauri::command]
#[specta::specta]
pub async fn list_restores(
    state: State<'_, AppState>,
    input: ListRestores,
) -> Result<Page<RestoreSummaryDto>, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `GetRestoreDetail`: result per item, Gantt of phases, safety backup and log.
#[tauri::command]
#[specta::specta]
pub async fn get_restore_detail(
    state: State<'_, AppState>,
    restore_id: String,
) -> Result<RestoreDetailDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetRestoreDetail { restore_id })
        .await?)
}
