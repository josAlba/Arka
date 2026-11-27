//! The space watch (SDD §10.9) and the notification centre (SDD §10.10, §14.14, §15).

use arka_application::dto::Page;
use arka_application::ops::alerts::dto::{AlertDto, AlertSummaryDto};
use arka_application::ops::commands::{ClearResolvedAlerts, MarkAlertsRead, ResolveAlert};
use arka_application::ops::queries::{AlertFilterInput, GetAlertSummary, ListAlerts};
use arka_application::ports::PageRequest;
use arka_application::space::commands::{CheckSpaceNow, SetSpaceWatch};
use arka_application::space::dto::{
    LowSpacePolicyDto, SpaceOverviewDto, SpaceSubjectDto, SpaceSubjectRefDto,
};
use arka_application::space::queries::GetSpaceOverview;
use tauri::State;

use super::{AppState, IpcError, backend};

/// `GetSpaceOverview`: every server and this computer, or one subject.
#[tauri::command]
#[specta::specta]
pub async fn get_space_overview(
    state: State<'_, AppState>,
    subject: Option<SpaceSubjectRefDto>,
) -> Result<SpaceOverviewDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetSpaceOverview { subject })
        .await?)
}

/// `SetSpaceWatch`: on or off, and the thresholds of a subject (`policy` absent: the global
/// ones).
#[tauri::command]
#[specta::specta]
pub async fn set_space_watch(
    state: State<'_, AppState>,
    subject: SpaceSubjectRefDto,
    enabled: bool,
    policy: Option<LowSpacePolicyDto>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetSpaceWatch {
            subject,
            enabled,
            policy,
        })
        .await?)
}

/// `CheckSpaceNow` ("Comprobar ahora"): measures now and answers the subject.
#[tauri::command]
#[specta::specta]
pub async fn check_space_now(
    state: State<'_, AppState>,
    subject: SpaceSubjectRefDto,
) -> Result<SpaceSubjectDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CheckSpaceNow { subject })
        .await?)
}

/// `ListAlerts`: the notification centre, newest first.
#[tauri::command]
#[specta::specta]
pub async fn list_alerts(
    state: State<'_, AppState>,
    filter: AlertFilterInput,
    page: PageRequest,
) -> Result<Page<AlertDto>, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(ListAlerts { filter, page })
        .await?)
}

/// `GetAlertSummary`: the badge of the bell.
#[tauri::command]
#[specta::specta]
pub async fn get_alert_summary(state: State<'_, AppState>) -> Result<AlertSummaryDto, IpcError> {
    Ok(backend(&state).await?.ask(GetAlertSummary).await?)
}

/// `MarkAlertsRead`: these alerts, or every unread one (`alertIds` absent). Answers how many.
#[tauri::command]
#[specta::specta]
pub async fn mark_alerts_read(
    state: State<'_, AppState>,
    alert_ids: Option<Vec<String>>,
) -> Result<u32, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(MarkAlertsRead { alert_ids })
        .await?)
}

/// `ResolveAlert`: resolved by hand.
#[tauri::command]
#[specta::specta]
pub async fn resolve_alert(state: State<'_, AppState>, alert_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ResolveAlert { alert_id })
        .await?)
}

/// `ClearResolvedAlerts` ("Limpiar resueltas"). Answers how many were deleted.
#[tauri::command]
#[specta::specta]
pub async fn clear_resolved_alerts(state: State<'_, AppState>) -> Result<u32, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ClearResolvedAlerts {
            older_than_days: None,
        })
        .await?)
}

/// After a successful `TestAccess` of a file access, measures the space of the server in the
/// background (SDD §10.9). Its watch, its health and its slot are respected by the command.
pub fn check_after_test(
    backend: std::sync::Arc<crate::wiring::Backend>,
    server_id: String,
    access: arka_application::dto::AccessKindDto,
) {
    use arka_application::dto::AccessKindDto;
    if !matches!(
        access,
        AccessKindDto::Sftp | AccessKindDto::Ftp | AccessKindDto::Local
    ) {
        return;
    }
    tokio::spawn(async move {
        let subject = SpaceSubjectRefDto {
            kind: arka_application::space::dto::SpaceSubjectKindDto::Server,
            id: server_id,
        };
        if let Err(e) = backend.dispatch(CheckSpaceNow { subject }).await {
            tracing::debug!(error = %e, "space not measured after the access test");
        }
    });
}
