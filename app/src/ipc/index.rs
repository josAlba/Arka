//! The index of each version (SDD §12.3): the report, its files, the search in every version,
//! the comparison of two versions and the HTML export.

use arka_application::dto::{
    ExportedReportDto, SearchFilesDto, VersionComparisonDto, VersionFilesDto, VersionReportDto,
};
use arka_application::queries::{
    CompareVersions, ExportVersionReport, GetVersionReport, ListVersionFiles, SearchFiles,
};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `GetVersionReport`: summary, host, server, task, phases, tables, objects, warnings, log
/// and statistics of the tree.
#[tauri::command]
#[specta::specta]
pub async fn get_version_report(
    state: State<'_, AppState>,
    input: GetVersionReport,
) -> Result<VersionReportDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `ListVersionFiles`: one folder of the index, with dates, permissions and fingerprints.
#[tauri::command]
#[specta::specta]
pub async fn list_version_files(
    state: State<'_, AppState>,
    input: ListVersionFiles,
) -> Result<VersionFilesDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `SearchFiles`: in which versions a file appears and with which fingerprint.
#[tauri::command]
#[specta::specta]
pub async fn search_files(
    state: State<'_, AppState>,
    input: SearchFiles,
) -> Result<SearchFilesDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `CompareVersions`: added, removed and modified files and the tables that differ.
#[tauri::command]
#[specta::specta]
pub async fn compare_versions(
    state: State<'_, AppState>,
    input: CompareVersions,
) -> Result<VersionComparisonDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `ExportVersionReport`: the report as a self-contained HTML page.
#[tauri::command]
#[specta::specta]
pub async fn export_version_report(
    state: State<'_, AppState>,
    input: ExportVersionReport,
) -> Result<ExportedReportDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}
