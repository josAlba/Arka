//! Operations (SDD §10.8): webhook, verification of the versions, `RebuildCatalog` and the export
//! / import of the configuration in XML (SDD §9.5).

use std::path::PathBuf;

use arka_application::ops::commands::{
    ImportConfig, RebuildCatalog, SetWebhook, StartVerification, TestWebhook, VerifyVersion,
};
use arka_application::ops::dto::{
    ConfigCountsDto, ImportPreviewDto, ImportResultDto, RebuildPreviewDto, RebuildResultDto,
    VerificationStatusDto, VersionIntegrityDto, WebhookTestDto,
};
use arka_application::ops::queries::{
    ExportConfig, GetVerificationStatus, PreviewImport, PreviewRebuildCatalog,
};
use secrecy::SecretString;
use serde::Serialize;
use tauri::{AppHandle, State};

use super::{AppState, IpcError, backend};

/// `SetWebhook`: `null` removes it. The URL goes to the keychain; the settings keep only
/// its display form.
#[tauri::command]
#[specta::specta]
pub async fn set_webhook(state: State<'_, AppState>, url: Option<String>) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    backend
        .dispatch(SetWebhook {
            url: url.map(SecretString::from),
        })
        .await?;
    backend.settings_changed();
    Ok(())
}

/// `TestWebhook`: posts a test message (`null` = the stored URL).
#[tauri::command]
#[specta::specta]
pub async fn test_webhook(
    state: State<'_, AppState>,
    url: Option<String>,
) -> Result<WebhookTestDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(TestWebhook {
            url: url.map(SecretString::from),
        })
        .await?)
}

/// `VerifyVersion` ("Verificar ahora").
#[tauri::command]
#[specta::specta]
pub async fn verify_version(
    state: State<'_, AppState>,
    version_id: String,
) -> Result<VersionIntegrityDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(VerifyVersion { version_id })
        .await?)
}

/// `StartVerification` ("Verificar todo ahora"): `false` if a pass is already running.
#[tauri::command]
#[specta::specta]
pub async fn start_verification(state: State<'_, AppState>) -> Result<bool, IpcError> {
    Ok(backend(&state).await?.dispatch(StartVerification).await?)
}

/// `GetVerificationStatus`: the schedule and the pass in flight.
#[tauri::command]
#[specta::specta]
pub async fn get_verification_status(
    state: State<'_, AppState>,
) -> Result<VerificationStatusDto, IpcError> {
    Ok(backend(&state).await?.ask(GetVerificationStatus).await?)
}

/// `PreviewRebuildCatalog`.
#[tauri::command]
#[specta::specta]
pub async fn preview_rebuild_catalog(
    state: State<'_, AppState>,
) -> Result<RebuildPreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(PreviewRebuildCatalog).await?)
}

/// `RebuildCatalog` (Ajustes → Diagnóstico → "Reconstruir el registro").
#[tauri::command]
#[specta::specta]
pub async fn rebuild_catalog(state: State<'_, AppState>) -> Result<RebuildResultDto, IpcError> {
    Ok(backend(&state).await?.dispatch(RebuildCatalog).await?)
}

/// What "Exportar…" did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ExportConfigResultDto {
    /// Where the file was saved; `null` if the user cancelled the dialog.
    pub path: Option<String>,
    pub counts: ConfigCountsDto,
}

/// Asks where to save (the save dialog of the system).
async fn ask_path(app: &AppHandle, file_name: &str) -> Option<PathBuf> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_file_name(file_name)
        .add_filter("XML", &["xml"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

/// `ExportConfig`, then the save dialog and the file.
#[tauri::command]
#[specta::specta]
pub async fn export_config(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ExportConfig,
) -> Result<ExportConfigResultDto, IpcError> {
    let backend = backend(&state).await?;
    let exported = backend.ask(input).await?;
    let Some(path) = ask_path(&app, &exported.file_name).await else {
        return Ok(ExportConfigResultDto {
            path: None,
            counts: exported.counts,
        });
    };
    tokio::fs::write(&path, exported.xml.as_bytes())
        .await
        .map_err(|e| IpcError::internal(format!("{}: {e}", path.display())))?;
    let shown = path.to_string_lossy().into_owned();
    backend.config_exported(&shown, &exported.counts).await;
    Ok(ExportConfigResultDto {
        path: Some(shown),
        counts: exported.counts,
    })
}

/// `PreviewImport`.
#[tauri::command]
#[specta::specta]
pub async fn preview_import(
    state: State<'_, AppState>,
    input: PreviewImport,
) -> Result<ImportPreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `ImportConfig`; the executor limits and the schedules follow the imported settings.
#[tauri::command]
#[specta::specta]
pub async fn import_config(
    state: State<'_, AppState>,
    input: ImportConfig,
) -> Result<ImportResultDto, IpcError> {
    Ok(backend(&state).await?.import_config(input).await?)
}
