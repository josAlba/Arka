//! Daily operations (4-ops, SDD §10.12–§10.14, §14.4, §14.16): scripts, run conditions,
//! the report and e-mail, the calendar and the import of `~/.ssh/config`.

use std::path::PathBuf;

use arka_application::daily::commands::{
    ImportSshHosts, SendReportNow, SetEmailPassword, TestEmail, TestHook, UpdateDailySettings,
};
use arka_application::daily::dto::{
    CalendarDto, DailySettingsDto, DeferredRunDto, HookTestDto, RetimePreviewDto,
    RunConditionsCheckDto, SshImportPreviewDto, SshImportResultDto, WeeklyReportDto,
};
use arka_application::daily::queries::{
    CheckRunConditions, ExportReportHtml, GetCalendar, GetDailySettings, GetWeeklyReport,
    ListDeferredRuns, PreviewRetime, PreviewSshImport,
};
use secrecy::SecretString;
use tauri::{AppHandle, State};

use super::{AppState, IpcError, backend};

/// `GetDailySettings`: Ajustes → Condiciones, Informe y Email.
#[tauri::command]
#[specta::specta]
pub async fn get_daily_settings(state: State<'_, AppState>) -> Result<DailySettingsDto, IpcError> {
    Ok(backend(&state).await?.ask(GetDailySettings {}).await?)
}

/// `UpdateDailySettings`.
#[tauri::command]
#[specta::specta]
pub async fn update_daily_settings(
    state: State<'_, AppState>,
    input: UpdateDailySettings,
) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    backend.dispatch(input).await?;
    backend.daily_changed();
    Ok(())
}

/// `SetEmailPassword`: to the keychain (absent or empty: forget it).
#[tauri::command]
#[specta::specta]
pub async fn set_email_password(
    state: State<'_, AppState>,
    password: Option<String>,
) -> Result<(), IpcError> {
    let backend = backend(&state).await?;
    backend
        .dispatch(SetEmailPassword {
            password: password.map(SecretString::from),
        })
        .await?;
    backend.daily_changed();
    Ok(())
}

/// `TestEmail`: "Enviar email de prueba". Answers the recipients.
#[tauri::command]
#[specta::specta]
pub async fn test_email(state: State<'_, AppState>) -> Result<Vec<String>, IpcError> {
    Ok(backend(&state).await?.dispatch(TestEmail {}).await?)
}

/// `TestHook`: "Probar" a script on its server.
#[tauri::command]
#[specta::specta]
pub async fn test_hook(
    state: State<'_, AppState>,
    input: TestHook,
) -> Result<HookTestDto, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `CheckRunConditions`: "Copiar ahora" asks when a condition is not met.
#[tauri::command]
#[specta::specta]
pub async fn check_run_conditions(
    state: State<'_, AppState>,
    plan_id: String,
) -> Result<RunConditionsCheckDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(CheckRunConditions { plan_id })
        .await?)
}

/// `ListDeferredRuns`: scheduled copies waiting for their conditions.
#[tauri::command]
#[specta::specta]
pub async fn list_deferred_runs(
    state: State<'_, AppState>,
) -> Result<Vec<DeferredRunDto>, IpcError> {
    Ok(backend(&state).await?.ask(ListDeferredRuns {}).await?)
}

/// `GetWeeklyReport`: the report of a period (the last one by default).
#[tauri::command]
#[specta::specta]
pub async fn get_weekly_report(
    state: State<'_, AppState>,
    input: GetWeeklyReport,
) -> Result<WeeklyReportDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `SendReportNow`: answers the channels that failed.
#[tauri::command]
#[specta::specta]
pub async fn send_report_now(state: State<'_, AppState>) -> Result<Vec<String>, IpcError> {
    Ok(backend(&state).await?.dispatch(SendReportNow {}).await?)
}

/// `ExportReportHtml`, then the save dialog. Answers the path (`null`: cancelled).
#[tauri::command]
#[specta::specta]
pub async fn export_report_html(
    app: AppHandle,
    state: State<'_, AppState>,
    input: ExportReportHtml,
) -> Result<Option<String>, IpcError> {
    let exported = backend(&state).await?.ask(input).await?;
    let Some(path) = ask_html_path(&app, &exported.file_name).await else {
        return Ok(None);
    };
    tokio::fs::write(&path, exported.html.as_bytes())
        .await
        .map_err(|e| IpcError::internal(format!("{}: {e}", path.display())))?;
    Ok(Some(path.to_string_lossy().into_owned()))
}

async fn ask_html_path(app: &AppHandle, file_name: &str) -> Option<PathBuf> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog()
        .file()
        .set_file_name(file_name)
        .add_filter("HTML", &["html"])
        .save_file(move |path| {
            let _ = tx.send(path);
        });
    rx.await.ok().flatten().and_then(|p| p.into_path().ok())
}

/// `GetCalendar`: the "Calendario" tab of Tareas.
#[tauri::command]
#[specta::specta]
pub async fn get_calendar(
    state: State<'_, AppState>,
    input: GetCalendar,
) -> Result<CalendarDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `PreviewRetime`: what dragging a block would do.
#[tauri::command]
#[specta::specta]
pub async fn preview_retime(
    state: State<'_, AppState>,
    input: PreviewRetime,
) -> Result<RetimePreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(input).await?)
}

/// `PreviewSshImport`: the hosts of `~/.ssh/config`.
#[tauri::command]
#[specta::specta]
pub async fn preview_ssh_import(
    state: State<'_, AppState>,
) -> Result<SshImportPreviewDto, IpcError> {
    Ok(backend(&state).await?.ask(PreviewSshImport {}).await?)
}

/// `ImportSshHosts`.
#[tauri::command]
#[specta::specta]
pub async fn import_ssh_hosts(
    state: State<'_, AppState>,
    input: ImportSshHosts,
) -> Result<SshImportResultDto, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}
