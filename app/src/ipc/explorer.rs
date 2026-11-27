//! The data explorer of a dump (SDD §14.13): the dialog before opening, opening (the
//! conversion, with `explorer://progress`), the session, the sheet, the inspector, the SQL
//! and its export, and closing.

use arka_application::commands::{CloseDataExplorer, OpenDataExplorer, StopExplorerQuery};
use arka_application::dto::{
    ExplorerCellValueDto, ExplorerExportDto, ExplorerPreviewDto, ExplorerProgressDto,
    ExplorerQueryResultDto, ExplorerRowsDto, ExplorerSessionDto,
};
use arka_application::queries::{
    BrowseExplorerTable, ExportExplorerResult, GetDataExplorer, GetExplorerCell,
    PreviewDataExplorer, RunExplorerQuery,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::{AppState, IpcError, backend};
use crate::events::EXPLORER_PROGRESS;

/// `explorer://progress`: the explorers whose conversion advanced, ≤ 10 Hz, and each one
/// once more with its final state.
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct ExplorerProgressPayload(pub Vec<ExplorerProgressDto>);

impl tauri_specta::Event for ExplorerProgressPayload {
    const NAME: &'static str = EXPLORER_PROGRESS;
}

/// `PreviewDataExplorer`: header, tables with rows and sizes, estimate and free space.
#[tauri::command]
#[specta::specta]
pub async fn preview_data_explorer(
    state: State<'_, AppState>,
    input: PreviewDataExplorer,
) -> Result<ExplorerPreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `OpenDataExplorer`. Resolves with the explorer id; the conversion is reported by
/// `explorer://progress`.
#[tauri::command]
#[specta::specta]
pub async fn open_data_explorer(
    state: State<'_, AppState>,
    input: OpenDataExplorer,
) -> Result<String, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `GetDataExplorer`: state, progress and, once ready, tables, structure and objects.
#[tauri::command]
#[specta::specta]
pub async fn get_data_explorer(
    state: State<'_, AppState>,
    explorer_id: String,
) -> Result<ExplorerSessionDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetDataExplorer { explorer_id })
        .await?)
}

/// `BrowseExplorerTable`: a page of a table (sort and filters).
#[tauri::command]
#[specta::specta]
pub async fn browse_explorer_table(
    state: State<'_, AppState>,
    input: BrowseExplorerTable,
) -> Result<ExplorerRowsDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `GetExplorerCell`: a whole cell (the inspector).
#[tauri::command]
#[specta::specta]
pub async fn get_explorer_cell(
    state: State<'_, AppState>,
    input: GetExplorerCell,
) -> Result<ExplorerCellValueDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `RunExplorerQuery`: one read-only statement.
#[tauri::command]
#[specta::specta]
pub async fn run_explorer_query(
    state: State<'_, AppState>,
    input: RunExplorerQuery,
) -> Result<ExplorerQueryResultDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `StopExplorerQuery` ("Detener"). Whether a statement was running.
#[tauri::command]
#[specta::specta]
pub async fn stop_explorer_query(
    state: State<'_, AppState>,
    explorer_id: String,
    query_id: String,
) -> Result<bool, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(StopExplorerQuery {
            explorer_id,
            query_id,
        })
        .await?)
}

/// `ExportExplorerResult`: the whole result as CSV or JSON.
#[tauri::command]
#[specta::specta]
pub async fn export_explorer_result(
    state: State<'_, AppState>,
    input: ExportExplorerResult,
) -> Result<ExplorerExportDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `CloseDataExplorer`: cancels, stops and deletes the temporary database.
#[tauri::command]
#[specta::specta]
pub async fn close_data_explorer(
    state: State<'_, AppState>,
    explorer_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CloseDataExplorer { explorer_id })
        .await?)
}
