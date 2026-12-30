//! Destinations (SDD §9.2, §9.3 Storage, §15): the Destinos screen, its wizard, the
//! destinations of a task and the volumes of this computer.

use arka_application::commands::inputs::TargetInput;
use arka_application::storage::commands::{
    AddDestination, CancelDestinationTransfer, ChangeDestinationPassword, ChangePlanTargets,
    CompactRepository, DeliverPendingCopies, DestinationDraftInput, DisableDestinationEncryption,
    EjectDestination, EjectVolume, EnableDestinationEncryption, ExportVersionAsZip, ExportedZipDto,
    LockDestination, MoveDestinationRoot, OpenRecoverySource, RemoveDestination, RepairOutcomeDto,
    RepairRepository, RepairVersion, ResumeDestinationTransfer, RotateDestinationKey,
    SetDestinationQuota, TestDestination, TransferDestination, TrustDestinationHostKey,
    UnlockDestination, UpdateDestination, VersionRepairDto,
};
use arka_application::storage::dto::{
    DedupRepositoryDto, DestinationAdviceDto, RecoveryKeyDto, RecoverySnapshotDto,
    RecoverySourceDto,
};
use arka_application::storage::dto::{
    DeliveryProgressDto, DeliveryRequestDto, DestinationDetailDto, DestinationDto,
    DestinationKindDto, DestinationListingDto, DestinationLocationInput, DestinationQuotaDto,
    DestinationTestDto, DestinationTransferDto, EjectReportDto, MoveRootReportDto, QuotaPreviewDto,
    TransferModeDto, TransferPreviewDto, TransferProgressDto, VolumeDto, VolumeLocationDto,
};
use arka_application::storage::queries::{
    BrowseDestination, DetectRecoverySources, DetectVolumes, GetDedupRepository,
    GetDestinationAdvice, GetDestinationDetail, GetDestinationTransfer, GetRecoverySnapshot,
    ListDestinationTransfers, ListDestinations, LocateVolume, PrepareDestinationEncryption,
    PreviewDestinationQuota, PreviewDestinationTransfer,
};
use secrecy::SecretString;
use serde::{Deserialize, Serialize};
use tauri::State;

use super::{AppState, IpcError, backend};
use crate::events::{DESTINATION_PROGRESS, TRANSFER_PROGRESS};

/// `destination://progress`: the deliveries of the synchronizer in flight (≤ 10 Hz).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct DestinationProgressPayload(pub Vec<DeliveryProgressDto>);

impl tauri_specta::Event for DestinationProgressPayload {
    const NAME: &'static str = DESTINATION_PROGRESS;
}

/// `transfer://progress`: the transfers between destinations in flight (≤ 10 Hz).
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
#[serde(transparent)]
pub struct TransferProgressPayload(pub Vec<TransferProgressDto>);

impl tauri_specta::Event for TransferProgressPayload {
    const NAME: &'static str = TRANSFER_PROGRESS;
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
    measure: Option<bool>,
) -> Result<DestinationTestDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(TestDestination {
            destination_id,
            draft,
            measure: measure.unwrap_or(false),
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

/// `GetDedupRepository`: the physical and logical space of the deduplicated repository of
/// a destination (`None`: it keeps no incremental version, or it cannot be read now).
#[tauri::command]
#[specta::specta]
pub async fn get_dedup_repository(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<Option<DedupRepositoryDto>, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetDedupRepository { destination_id })
        .await?)
}

/// `CompactRepository` ("Compactar ahora", SDD §10.16): the compaction runs in the
/// background and leaves its summary in the activity.
#[tauri::command]
#[specta::specta]
pub async fn compact_repository(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<(), IpcError> {
    backend(&state)
        .await?
        .dispatch(CompactRepository { destination_id })
        .await?;
    Ok(())
}

/// `RepairRepository` ("Reparar", SDD §10.8): writes again to the deduplicated repository
/// of a destination the chunks its damaged packs held, copied from the other connected
/// destinations that have them, and verifies again its corrupt copies.
#[tauri::command]
#[specta::specta]
pub async fn repair_repository(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<RepairOutcomeDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RepairRepository { destination_id })
        .await?)
}

/// `RepairVersion` ("Reparar" a version, SDD §10.8): looks again for its missing and
/// damaged copies and writes them again from another destination that has the version.
#[tauri::command]
#[specta::specta]
pub async fn repair_version(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<VersionRepairDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RepairVersion { version_id })
        .await?)
}

/// `ExportVersionAsZip` ("Exportar como zip", SDD §16.4): a deduplicated version as a
/// plain zip in a folder of this computer.
#[tauri::command]
#[specta::specta]
pub async fn export_version_as_zip(
    state: State<'_, AppState>,
    version_id: String,
    folder: String,
) -> Result<ExportedZipDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ExportVersionAsZip { version_id, folder })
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

/// `TransferDestination` ("Transferir a otro destino…", SDD §6.11.2) → the id of the transfer.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn transfer_destination(
    state: State<'_, AppState>,
    from_id: String,
    to_id: String,
    mode: TransferModeDto,
    plan_ids: Option<Vec<String>>,
    retarget_plans: bool,
    remove_source: bool,
    allow_decrypt: Option<bool>,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(TransferDestination {
            from_id,
            to_id,
            mode,
            plan_ids,
            retarget_plans,
            remove_source,
            allow_decrypt: allow_decrypt.unwrap_or(false),
        })
        .await?)
}

/// `ResumeDestinationTransfer` ("Reanudar").
#[tauri::command]
#[specta::specta]
pub async fn resume_destination_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ResumeDestinationTransfer { transfer_id })
        .await?)
}

/// `CancelDestinationTransfer`.
#[tauri::command]
#[specta::specta]
pub async fn cancel_destination_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CancelDestinationTransfer { transfer_id })
        .await?)
}

/// `PreviewDestinationTransfer`: the summary of the transfer wizard.
#[tauri::command]
#[specta::specta]
pub async fn preview_destination_transfer(
    state: State<'_, AppState>,
    from_id: String,
    to_id: String,
    mode: TransferModeDto,
    plan_ids: Option<Vec<String>>,
) -> Result<TransferPreviewDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(PreviewDestinationTransfer {
            from_id,
            to_id,
            mode,
            plan_ids,
        })
        .await?)
}

/// `GetDestinationTransfer`.
#[tauri::command]
#[specta::specta]
pub async fn get_destination_transfer(
    state: State<'_, AppState>,
    transfer_id: String,
) -> Result<DestinationTransferDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetDestinationTransfer { transfer_id })
        .await?)
}

/// `ListDestinationTransfers`: the recent transfers (the open ones with `openOnly`).
#[tauri::command]
#[specta::specta]
pub async fn list_destination_transfers(
    state: State<'_, AppState>,
    open_only: bool,
) -> Result<Vec<DestinationTransferDto>, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(ListDestinationTransfers { open_only })
        .await?)
}

/// `SetDestinationQuota` (SDD §6.11.3): `null` removes the maximum.
#[tauri::command]
#[specta::specta]
pub async fn set_destination_quota(
    state: State<'_, AppState>,
    destination_id: String,
    quota: Option<DestinationQuotaDto>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetDestinationQuota {
            destination_id,
            quota,
        })
        .await?)
}

/// `PreviewDestinationQuota`: the editor of the maximum space.
#[tauri::command]
#[specta::specta]
pub async fn preview_destination_quota(
    state: State<'_, AppState>,
    destination_id: String,
    quota: DestinationQuotaDto,
) -> Result<QuotaPreviewDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(PreviewDestinationQuota {
            destination_id,
            quota,
        })
        .await?)
}

fn secret(value: String) -> SecretString {
    SecretString::from(value)
}

/// `PrepareDestinationEncryption`: a new recovery key for the recovery sheet (SDD §16.1).
#[tauri::command]
#[specta::specta]
pub async fn prepare_destination_encryption(
    state: State<'_, AppState>,
) -> Result<RecoveryKeyDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(PrepareDestinationEncryption)
        .await?)
}

/// `EnableDestinationEncryption`.
#[tauri::command]
#[specta::specta]
pub async fn enable_destination_encryption(
    state: State<'_, AppState>,
    destination_id: String,
    password: String,
    recovery_key: String,
    remember: bool,
    previous_password: Option<String>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(EnableDestinationEncryption {
            destination_id,
            password: secret(password),
            recovery_key: secret(recovery_key),
            remember,
            previous_password: previous_password.map(secret),
        })
        .await?)
}

/// `ChangeDestinationPassword` (with the current password or the recovery key).
#[tauri::command]
#[specta::specta]
pub async fn change_destination_password(
    state: State<'_, AppState>,
    destination_id: String,
    current_password: Option<String>,
    recovery_key: Option<String>,
    new_password: String,
    remember: bool,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ChangeDestinationPassword {
            destination_id,
            current_password: current_password.map(secret),
            recovery_key: recovery_key.map(secret),
            new_password: secret(new_password),
            remember,
        })
        .await?)
}

/// `RotateDestinationKey`.
#[tauri::command]
#[specta::specta]
pub async fn rotate_destination_key(
    state: State<'_, AppState>,
    destination_id: String,
    password: String,
    recovery_key: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(RotateDestinationKey {
            destination_id,
            password: secret(password),
            recovery_key: secret(recovery_key),
        })
        .await?)
}

/// `DisableDestinationEncryption`.
#[tauri::command]
#[specta::specta]
pub async fn disable_destination_encryption(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DisableDestinationEncryption { destination_id })
        .await?)
}

/// `UnlockDestination` (the password or the recovery key; optionally remembered).
#[tauri::command]
#[specta::specta]
pub async fn unlock_destination(
    state: State<'_, AppState>,
    destination_id: String,
    password: Option<String>,
    recovery_key: Option<String>,
    remember: bool,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(UnlockDestination {
            destination_id,
            password: password.map(secret),
            recovery_key: recovery_key.map(secret),
            remember,
        })
        .await?)
}

/// `LockDestination` ("Bloquear": forgets it in this session and in the keychain).
#[tauri::command]
#[specta::specta]
pub async fn lock_destination(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(LockDestination { destination_id })
        .await?)
}

/// `GetDestinationAdvice` (SDD §6.11.1): estimates and recommendation of the wizards.
#[tauri::command]
#[specta::specta]
pub async fn get_destination_advice(
    state: State<'_, AppState>,
    plan_id: Option<String>,
    size_bytes: Option<u64>,
) -> Result<DestinationAdviceDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetDestinationAdvice {
            plan_id,
            size_bytes,
        })
        .await?)
}

/// `DetectRecoverySources` ("Recuperar desde mis copias", SDD §16.2).
#[tauri::command]
#[specta::specta]
pub async fn detect_recovery_sources(
    state: State<'_, AppState>,
) -> Result<Vec<RecoverySourceDto>, IpcError> {
    Ok(backend(&state).await?.ask(DetectRecoverySources).await?)
}

/// `OpenRecoverySource`: the source becomes a destination and its keys are opened.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn open_recovery_source(
    state: State<'_, AppState>,
    destination_id: Option<String>,
    volume_uuid: Option<String>,
    root: Option<String>,
    kind: Option<DestinationKindDto>,
    password: Option<String>,
    recovery_key: Option<String>,
    remember: bool,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(OpenRecoverySource {
            destination_id,
            volume_uuid,
            root,
            kind,
            password: password.map(secret),
            recovery_key: recovery_key.map(secret),
            remember,
        })
        .await?)
}

/// `GetRecoverySnapshot`: the configuration of a source and what its catalog holds.
#[tauri::command]
#[specta::specta]
pub async fn get_recovery_snapshot(
    state: State<'_, AppState>,
    destination_id: String,
) -> Result<RecoverySnapshotDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetRecoverySnapshot { destination_id })
        .await?)
}
