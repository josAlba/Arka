//! Schematic and registry of copies and activity.

use arka_application::commands::{DeleteVersion, PinVersion, UnpinVersion};
use arka_application::dto::{ActivityPage, Page, SchematicDto, VersionDto};
use arka_application::ports::{ActivityPageRequest, PageRequest};
use arka_application::queries::{
    ActivityFilterInput, GetSchematic, ListActivity, ListVersions, VersionFilterInput,
};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `GetSchematic`: the main screen.
#[tauri::command]
#[specta::specta]
pub async fn get_schematic(state: State<'_, AppState>) -> Result<SchematicDto, IpcError> {
    Ok(backend(&state).await?.ask(GetSchematic).await?)
}

/// `ListVersions`: registry of copies, newest first (deleted included).
#[tauri::command]
#[specta::specta]
pub async fn list_versions(
    state: State<'_, AppState>,
    filter: VersionFilterInput,
    page: PageRequest,
) -> Result<Page<VersionDto>, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(ListVersions { filter, page })
        .await?)
}

/// `ListActivity`: activity log, newest first.
#[tauri::command]
#[specta::specta]
pub async fn list_activity(
    state: State<'_, AppState>,
    filter: ActivityFilterInput,
    page: ActivityPageRequest,
) -> Result<ActivityPage, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(ListActivity { filter, page })
        .await?)
}

/// `PinVersion`: retention never deletes it.
#[tauri::command]
#[specta::specta]
pub async fn pin_version(state: State<'_, AppState>, version_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(PinVersion { version_id })
        .await?)
}

/// `UnpinVersion`.
#[tauri::command]
#[specta::specta]
pub async fn unpin_version(state: State<'_, AppState>, version_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(UnpinVersion { version_id })
        .await?)
}

/// `DeleteVersion`: deletes the file; the entry stays in the registry as `deleted`.
#[tauri::command]
#[specta::specta]
pub async fn delete_version(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DeleteVersion { version_id })
        .await?)
}

/// Shows the file of a version in the Finder (its folder if the file is gone).
#[tauri::command]
#[specta::specta]
pub async fn reveal_in_finder(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<(), IpcError> {
    let path = backend(&state).await?.version_file(&version_id).await?;
    crate::power::reveal_in_finder(&path).await
}
