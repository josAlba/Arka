//! Bandwidth limits (SDD §10.17, §15): the general limit, the one of each destination and of
//! each server.

use arka_application::bandwidth::commands::{
    SetDestinationBandwidth, SetGlobalBandwidth, SetServerBandwidth,
};
use arka_application::bandwidth::dto::{BandwidthDto, BandwidthPolicyDto};
use arka_application::bandwidth::queries::GetBandwidth;
use tauri::State;

use super::{AppState, IpcError, backend};

/// `GetBandwidth`: every limit, and the ones in force now.
#[tauri::command]
#[specta::specta]
pub async fn get_bandwidth(state: State<'_, AppState>) -> Result<BandwidthDto, IpcError> {
    Ok(backend(&state).await?.ask(GetBandwidth {}).await?)
}

/// `SetGlobalBandwidth`: the general limit (`null`: none).
#[tauri::command]
#[specta::specta]
pub async fn set_global_bandwidth(
    state: State<'_, AppState>,
    policy: Option<BandwidthPolicyDto>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetGlobalBandwidth { policy })
        .await?)
}

/// `SetDestinationBandwidth`: the limit of a network destination (`null`: none).
#[tauri::command]
#[specta::specta]
pub async fn set_destination_bandwidth(
    state: State<'_, AppState>,
    destination_id: String,
    policy: Option<BandwidthPolicyDto>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetDestinationBandwidth {
            destination_id,
            policy,
        })
        .await?)
}

/// `SetServerBandwidth`: the limit of a server (`null`: none) and whether it also applies
/// to its databases.
#[tauri::command]
#[specta::specta]
pub async fn set_server_bandwidth(
    state: State<'_, AppState>,
    server_id: String,
    policy: Option<BandwidthPolicyDto>,
    apply_to_databases: bool,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetServerBandwidth {
            server_id,
            policy,
            apply_to_databases,
        })
        .await?)
}
