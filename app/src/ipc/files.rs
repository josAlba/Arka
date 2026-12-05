//! The server file explorer (SDD §14.12, §15): browse, folders, renames, deletions (as jobs
//! of the queue), the text editor with atomic saves, uploads and downloads through the
//! transfer queue (`files://transfers`), "Descargar a…" with the system dialog and
//! "Versiones en las copias". Every command only dispatches.

use arka_application::files::commands::{
    CancelTransfer, ClearTransfers, CreateRemoteFolder, DeleteRemotePaths, EnqueueDownload,
    EnqueueUpload, RenameRemotePath, RetryTransfer, SaveTextFile, WriteIgnoreFile,
};
use arka_application::files::dto::{
    FsDeletePreviewDto, FsExplorerDto, FsFileVersionsDto, FsListingDto, FsSaveOutcomeDto,
    FsTextFileDto, FsTransferDto, FsUploadPreviewDto,
};
use arka_application::files::queries::{
    GetFileExplorer, GetFileVersions, ListRemoteDir, ListTransfers, OpenTextFile, PreviewDelete,
    PreviewUpload, ReadVersionFile,
};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use super::{AppState, IpcError, backend};
use crate::events::FILES_TRANSFERS;

/// `files://transfers`: the whole queue whenever it changes (≤ 5 Hz).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct FileTransfersPayload(pub Vec<FsTransferDto>);

impl tauri_specta::Event for FileTransfersPayload {
    const NAME: &'static str = FILES_TRANSFERS;
}

/// `GetFileExplorer`: accesses with their locks, where it opens and the quick places.
#[tauri::command]
#[specta::specta]
pub async fn get_file_explorer(
    state: State<'_, AppState>,
    input: GetFileExplorer,
) -> Result<FsExplorerDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `ListRemoteDir`: one level, folders first.
#[tauri::command]
#[specta::specta]
pub async fn list_remote_dir(
    state: State<'_, AppState>,
    input: ListRemoteDir,
) -> Result<FsListingDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `CreateRemoteFolder`. Resolves with its path.
#[tauri::command]
#[specta::specta]
pub async fn create_remote_folder(
    state: State<'_, AppState>,
    input: CreateRemoteFolder,
) -> Result<String, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `RenameRemotePath`. Resolves with the new path.
#[tauri::command]
#[specta::specta]
pub async fn rename_remote_path(
    state: State<'_, AppState>,
    input: RenameRemotePath,
) -> Result<String, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `PreviewDelete`: counts, size and the backups that include it.
#[tauri::command]
#[specta::specta]
pub async fn preview_delete(
    state: State<'_, AppState>,
    input: PreviewDelete,
) -> Result<FsDeletePreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `DeleteRemotePaths` (after the confirmation). Resolves with the job id.
#[tauri::command]
#[specta::specta]
pub async fn delete_remote_paths(
    state: State<'_, AppState>,
    input: DeleteRemotePaths,
) -> Result<String, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `OpenTextFile`: the editor (or why the file cannot be edited).
#[tauri::command]
#[specta::specta]
pub async fn open_text_file(
    state: State<'_, AppState>,
    input: OpenTextFile,
) -> Result<FsTextFileDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `SaveTextFile`: saved, or a conflict with what is there now.
#[tauri::command]
#[specta::specta]
pub async fn save_text_file(
    state: State<'_, AppState>,
    input: SaveTextFile,
) -> Result<FsSaveOutcomeDto, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `WriteIgnoreFile`: the `.arkaignore` of a folder (SDD §6.3.2): saved, or a conflict.
#[tauri::command]
#[specta::specta]
pub async fn write_ignore_file(
    state: State<'_, AppState>,
    input: WriteIgnoreFile,
) -> Result<FsSaveOutcomeDto, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `PreviewUpload`: the dropped items and which names are taken.
#[tauri::command]
#[specta::specta]
pub async fn preview_upload(
    state: State<'_, AppState>,
    input: PreviewUpload,
) -> Result<FsUploadPreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `EnqueueUpload`. Resolves with the job ids.
#[tauri::command]
#[specta::specta]
pub async fn enqueue_upload(
    state: State<'_, AppState>,
    input: EnqueueUpload,
) -> Result<Vec<String>, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// "Descargar a…": the folder dialog of the system (`null` if cancelled).
#[tauri::command]
#[specta::specta]
pub async fn pick_download_folder(app: AppHandle) -> Result<Option<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_folder(move |path| {
        let _ = tx.send(path);
    });
    Ok(rx
        .await
        .ok()
        .flatten()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned()))
}

/// "Elegir…" de una clave privada SSH: el diálogo de fichero del sistema (`null` si se cancela).
#[tauri::command]
#[specta::specta]
pub async fn pick_private_key(app: AppHandle) -> Result<Option<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_file(move |path| {
        let _ = tx.send(path);
    });
    Ok(rx
        .await
        .ok()
        .flatten()
        .and_then(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned()))
}

/// "Subir…": the file dialog of the system (several files; empty if cancelled).
#[tauri::command]
#[specta::specta]
pub async fn pick_upload_files(app: AppHandle) -> Result<Vec<String>, IpcError> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().pick_files(move |paths| {
        let _ = tx.send(paths);
    });
    Ok(rx
        .await
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|p| p.into_path().ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect())
}

/// `EnqueueDownload`. Resolves with the job ids.
#[tauri::command]
#[specta::specta]
pub async fn enqueue_download(
    state: State<'_, AppState>,
    input: EnqueueDownload,
) -> Result<Vec<String>, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `ListTransfers`: the queue.
#[tauri::command]
#[specta::specta]
pub async fn list_transfers(state: State<'_, AppState>) -> Result<Vec<FsTransferDto>, IpcError> {
    Ok(backend(&state).await?.ask(ListTransfers).await?)
}

/// `CancelTransfer`. Whether it was cancelled.
#[tauri::command]
#[specta::specta]
pub async fn cancel_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<bool, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CancelTransfer { transfer_id })
        .await?)
}

/// `RetryTransfer`.
#[tauri::command]
#[specta::specta]
pub async fn retry_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RetryTransfer { transfer_id })
        .await?)
}

/// `ClearTransfers`: forgets the finished jobs.
#[tauri::command]
#[specta::specta]
pub async fn clear_transfers(state: State<'_, AppState>) -> Result<(), IpcError> {
    Ok(backend(&state).await?.dispatch(ClearTransfers).await?)
}

/// `GetFileVersions`: "Versiones en las copias" of a server file.
#[tauri::command]
#[specta::specta]
pub async fn get_file_versions(
    state: State<'_, AppState>,
    input: GetFileVersions,
) -> Result<FsFileVersionsDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `ReadVersionFile`: a file inside a version (the diff against the current one).
#[tauri::command]
#[specta::specta]
pub async fn read_version_file(
    state: State<'_, AppState>,
    input: ReadVersionFile,
) -> Result<FsTextFileDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}
