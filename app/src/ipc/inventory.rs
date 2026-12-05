//! Servers and their accesses.

use arka_application::commands::inputs::AccessInput;
use arka_application::commands::{
    AddAccess, RegisterServer, RemoveAccess, RemoveServer, TestAccess, TestTunnel, TrustHostKey,
    UpdateServer,
};
use arka_application::dto::{
    AccessKindDto, AccessTestDto, BrowseDto, FileSelectionPreviewDto, ServerDetailDto,
    ServerSummaryDto,
};
use arka_application::queries::{BrowseSource, GetServer, ListServers, PreviewFileSelection};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `ListServers`: the Servers screen (optionally of one group; `"ungrouped"` = without one).
#[tauri::command]
#[specta::specta]
pub async fn list_servers(
    state: State<'_, AppState>,
    group_id: Option<String>,
) -> Result<Vec<ServerSummaryDto>, IpcError> {
    Ok(backend(&state).await?.ask(ListServers { group_id }).await?)
}

/// `GetServer`: accesses (without secrets) and plans of a server.
#[tauri::command]
#[specta::specta]
pub async fn get_server(
    state: State<'_, AppState>,
    server_id: String,
) -> Result<ServerDetailDto, IpcError> {
    Ok(backend(&state).await?.ask(GetServer { server_id }).await?)
}

/// `RegisterServer`: secrets go to the keychain. Resolves with the new server id.
#[tauri::command]
#[specta::specta]
pub async fn register_server(
    state: State<'_, AppState>,
    input: RegisterServer,
) -> Result<String, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?.to_string())
}

/// `UpdateServer`: name, host, tags and the configuration of its accesses.
#[tauri::command]
#[specta::specta]
pub async fn update_server(
    state: State<'_, AppState>,
    input: UpdateServer,
) -> Result<(), IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `AddAccess`.
#[tauri::command]
#[specta::specta]
pub async fn add_access(
    state: State<'_, AppState>,
    server_id: String,
    access: AccessInput,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(AddAccess { server_id, access })
        .await?)
}

/// `RemoveAccess` (refused while a plan uses it).
#[tauri::command]
#[specta::specta]
pub async fn remove_access(
    state: State<'_, AppState>,
    server_id: String,
    kind: AccessKindDto,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RemoveAccess { server_id, kind })
        .await?)
}

/// `RemoveServer` (refused while it has plans).
#[tauri::command]
#[specta::specta]
pub async fn remove_server(state: State<'_, AppState>, server_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RemoveServer { server_id })
        .await?)
}

/// `TestAccess`: latency, server version and (SFTP) the host key to confirm.
#[tauri::command]
#[specta::specta]
pub async fn test_access(
    state: State<'_, AppState>,
    server_id: String,
    kind: AccessKindDto,
) -> Result<AccessTestDto, IpcError> {
    let backend = backend(&state).await?;
    let report = backend
        .dispatch(TestAccess {
            server_id: server_id.clone(),
            kind,
        })
        .await?;
    // The space of its disks (SDD §10.9; in the background).
    crate::ipc::alerts::check_after_test(backend.clone(), server_id.clone(), kind);
    // SSH and this computer: can they run `git`? (SDD §6.14; in the background.)
    crate::ipc::git_runtime::probe_after_test(backend, server_id, kind);
    Ok(report)
}

/// `TestTunnel` ("Probar SSH"): only the SSH tunnel of a database access, its latency and
/// the host key to confirm (SDD §14.4).
#[tauri::command]
#[specta::specta]
pub async fn test_tunnel(
    state: State<'_, AppState>,
    server_id: String,
    kind: AccessKindDto,
) -> Result<AccessTestDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(TestTunnel { server_id, kind })
        .await?)
}

/// `TrustHostKey` (TOFU): the SSH host key of an SFTP access (`kind` absent or `sftp`), of
/// the tunnel of a database (`mysql`/`postgres`) or the certificate of FTPS (`ftp`).
#[tauri::command]
#[specta::specta]
pub async fn trust_host_key(
    state: State<'_, AppState>,
    server_id: String,
    fingerprint: String,
    kind: Option<AccessKindDto>,
    jump: Option<bool>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(TrustHostKey {
            server_id,
            fingerprint,
            kind,
            jump: jump.unwrap_or(false),
        })
        .await?)
}

/// `BrowseSource` (live): databases → tables, or a remote directory.
#[tauri::command]
#[specta::specta]
pub async fn browse_source(
    state: State<'_, AppState>,
    input: BrowseSource,
) -> Result<BrowseDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `PreviewFileSelection` (live): files and bytes the globs select under a root.
#[tauri::command]
#[specta::specta]
pub async fn preview_file_selection(
    state: State<'_, AppState>,
    input: PreviewFileSelection,
) -> Result<FileSelectionPreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}
