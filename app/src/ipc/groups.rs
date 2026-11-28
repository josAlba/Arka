//! Server groups (SDD §6.10): management, membership and the group actions.

use arka_application::commands::{
    CreateServerGroup, DeleteServerGroup, DisableServerGroupPlans, EnableServerGroupPlans,
    MoveServerToGroup, RenameServerGroup, ReorderServerGroups, RunServerGroupNow,
};
use arka_application::dto::{GroupRunDto, IdentityColorDto, ServerGroupDto};
use arka_application::queries::ListServerGroups;
use tauri::State;

use super::{AppState, IpcError, backend};

/// `ListServerGroups`: groups by position with their counts, state and space.
#[tauri::command]
#[specta::specta]
pub async fn list_server_groups(
    state: State<'_, AppState>,
) -> Result<Vec<ServerGroupDto>, IpcError> {
    Ok(backend(&state).await?.ask(ListServerGroups).await?)
}

/// `CreateServerGroup` (at the end of the list). Without `color`, the next tone of the
/// identity palette. Resolves with the new group id.
#[tauri::command]
#[specta::specta]
pub async fn create_server_group(
    state: State<'_, AppState>,
    name: String,
    color: Option<IdentityColorDto>,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CreateServerGroup { name, color })
        .await?
        .to_string())
}

/// `RenameServerGroup` (names are unique ignoring case).
#[tauri::command]
#[specta::specta]
pub async fn rename_server_group(
    state: State<'_, AppState>,
    group_id: String,
    name: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RenameServerGroup { group_id, name })
        .await?)
}

/// `ReorderServerGroups`: every group id, in the new order.
#[tauri::command]
#[specta::specta]
pub async fn reorder_server_groups(
    state: State<'_, AppState>,
    group_ids: Vec<String>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ReorderServerGroups { group_ids })
        .await?)
}

/// `DeleteServerGroup`: its servers go to "Sin grupo" (never deleted).
#[tauri::command]
#[specta::specta]
pub async fn delete_server_group(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DeleteServerGroup { group_id })
        .await?)
}

/// `MoveServerToGroup` (`groupId: null` = "Sin grupo"); also dragging in the schematic.
#[tauri::command]
#[specta::specta]
pub async fn move_server_to_group(
    state: State<'_, AppState>,
    server_id: String,
    group_id: Option<String>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(MoveServerToGroup {
            server_id,
            group_id,
        })
        .await?)
}

/// `RunServerGroupNow`: "Copiar todo ahora" (every enabled task of the group).
#[tauri::command]
#[specta::specta]
pub async fn run_server_group_now(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<GroupRunDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RunServerGroupNow { group_id })
        .await?)
}

/// `EnableServerGroupPlans`: every task of the group's servers.
#[tauri::command]
#[specta::specta]
pub async fn enable_server_group_plans(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(EnableServerGroupPlans { group_id })
        .await?)
}

/// `DisableServerGroupPlans`: every task of the group's servers.
#[tauri::command]
#[specta::specta]
pub async fn disable_server_group_plans(
    state: State<'_, AppState>,
    group_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DisableServerGroupPlans { group_id })
        .await?)
}
