//! Destinations (SDD §9.2, §9.3 Storage, §15): the Destinos screen, its wizard, the
//! destinations of a task and the volumes of this computer.

use arka_application::commands::inputs::TargetInput;
use arka_application::storage::commands::{
    AddDestination, ChangePlanTargets, DeliverPendingCopies, DestinationDraftInput,
    EjectDestination, EjectVolume, MoveDestinationRoot, RemoveDestination, TestDestination,
    TrustDestinationHostKey, UpdateDestination,
};
use arka_application::storage::dto::{
    DeliveryProgressDto, DeliveryRequestDto, DestinationDetailDto, DestinationDto,
    DestinationKindDto, DestinationListingDto, DestinationLocationInput, DestinationTestDto,
    EjectReportDto, MoveRootReportDto, VolumeDto, VolumeLocationDto,
};
use arka_application::storage::queries::{
    BrowseDestination, DetectVolumes, GetDestinationDetail, ListDestinations, LocateVolume,
};
use serde::{Deserialize, Serialize};
use tauri::State;

use super::{AppState, IpcError, backend};
use crate::events::DESTINATION_PROGRESS;

/// `destination://progress`: the deliveries of the synchronizer in flight (≤ 10 Hz).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct DestinationProgressPayload(pub Vec<DeliveryProgressDto>);

impl tauri_specta::Event for DestinationProgressPayload {
    const NAME: &'static str = DESTINATION_PROGRESS;
}

/// `ListDestinations`: the Destinos screen and the fourth column of the schematic.
#[tauri::command]
#[specta::specta]
pub async fn list_destinations(
    state: State<'_, AppState>,
) -> Result<Vec<DestinationDto>, IpcError> {
    Ok(backend(&state).await?.ask(ListDestinations {}).await?)
}

/// `GetDestinationDetail`: the side panel of a destination.
#[tauri::command]
#[specta::specta]
pub async fn get_destination_detail(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<DestinationDetailDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetDestinationDetail { destination_id })
        .await?)
}

/// `DetectVolumes`: the mounted volumes (wizard, ghost node).
#[tauri::command]
#[specta::specta]
pub async fn detect_volumes(state: State<'_, AppState>) -> Result<Vec<VolumeDto>, IpcError> {
    Ok(backend(&state).await?.ask(DetectVolumes {}).await?)
}

/// `BrowseDestination`: the folders of a destination or of a draft.
#[tauri::command]
#[specta::specta]
pub async fn browse_destination(
    state: State<'_, AppState>,
    destination_id: Option<String>,
    draft: Option<DestinationDraftInput>,
    path: String,
) -> Result<DestinationListingDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(BrowseDestination {
            destination_id,
            draft,
            path,
        })
        .await?)
}

/// `LocateVolume`: is a folder of this computer on a removable volume?
#[tauri::command]
#[specta::specta]
pub async fn locate_volume(
    state: State<'_, AppState>,
    path: String,
) -> Result<VolumeLocationDto, IpcError> {
    Ok(backend(&state).await?.ask(LocateVolume { path }).await?)
}

/// `AddDestination`: returns its id.
#[tauri::command]
#[specta::specta]
pub async fn add_destination(
    state: State<'_, AppState>,
    name: String,
    kind: DestinationKindDto,
    location: DestinationLocationInput,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(AddDestination {
            name,
            kind,
            location,
        })
        .await?)
}

/// `UpdateDestination`.
#[tauri::command]
#[specta::specta]
pub async fn update_destination(
    state: State<'_, AppState>,
    destination_id: String,
    name: String,
    kind: DestinationKindDto,
    location: Option<DestinationLocationInput>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(UpdateDestination {
            destination_id,
            name,
            kind,
            location,
        })
        .await?)
}

/// `RemoveDestination`.
#[tauri::command]
#[specta::specta]
pub async fn remove_destination(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RemoveDestination { destination_id })
        .await?)
}

/// `TestDestination` ("Probar").
#[tauri::command]
#[specta::specta]
pub async fn test_destination(
    state: State<'_, AppState>,
    destination_id: Option<String>,
    draft: Option<DestinationDraftInput>,
) -> Result<DestinationTestDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(TestDestination {
            destination_id,
            draft,
        })
        .await?)
}

/// `MoveDestinationRoot`.
#[tauri::command]
#[specta::specta]
pub async fn move_destination_root(
    state: State<'_, AppState>,
    destination_id: String,
    root: String,
) -> Result<MoveRootReportDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(MoveDestinationRoot {
            destination_id,
            root,
        })
        .await?)
}

/// `EjectDestination` ("Expulsar").
#[tauri::command]
#[specta::specta]
pub async fn eject_destination(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<EjectReportDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(EjectDestination { destination_id })
        .await?)
}

/// `EjectVolume` («Ya puedes expulsarlo»).
#[tauri::command]
#[specta::specta]
pub async fn eject_volume(
    state: State<'_, AppState>,
    volume_uuid: Option<String>,
    plan_id: Option<String>,
) -> Result<EjectReportDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(EjectVolume {
            volume_uuid,
            plan_id,
        })
        .await?)
}

/// `DeliverPendingCopies` ("Entregar ahora").
#[tauri::command]
#[specta::specta]
pub async fn deliver_pending_copies(
    state: State<'_, AppState>,
    destination_id: Option<String>,
) -> Result<DeliveryRequestDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DeliverPendingCopies { destination_id })
        .await?)
}

/// `ChangePlanTargets`: the primary destination and the copies of a task.
#[tauri::command]
#[specta::specta]
pub async fn change_plan_targets(
    state: State<'_, AppState>,
    plan_id: String,
    targets: Vec<TargetInput>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ChangePlanTargets { plan_id, targets })
        .await?)
}

/// `TrustDestinationHostKey`: confirm the key shown by "Probar" (TOFU).
#[tauri::command]
#[specta::specta]
pub async fn trust_destination_host_key(
    state: State<'_, AppState>,
    destination_id: String,
    fingerprint: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(TrustDestinationHostKey {
            destination_id,
            fingerprint,
        })
        .await?)
}
