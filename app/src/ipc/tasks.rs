//! Tasks (backup plans).

use arka_application::commands::inputs::{RetentionInput, ScheduleInput};
use arka_application::commands::{
    ChangeRetention, CreatePlan, DeletePlan, DisablePlan, DuplicatePlan, EnablePlan, UpdatePlan,
};
use arka_application::dto::{
    PlanDetailDto, PlanSummaryDto, RetentionPreviewDto, SchedulePreviewDto,
};
use arka_application::queries::{
    DatabaseListDto, GetPlan, GetPlanDetail, ListDatabases, ListPlans, PlanDefinitionDto,
    PreviewRetention, PreviewSchedule,
};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `ListPlans`: the Tasks screen (optionally of one server, or of the servers of one group;
/// `groupId: "ungrouped"` = the servers without a group).
#[tauri::command]
#[specta::specta]
pub async fn list_plans(
    state: State<'_, AppState>,
    server_id: Option<String>,
    group_id: Option<String>,
) -> Result<Vec<PlanSummaryDto>, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(ListPlans {
            server_id,
            group_id,
        })
        .await?)
}

/// `ListDatabases`: the Bases de datos tab (the database accesses and what the tasks cover).
#[tauri::command]
#[specta::specta]
pub async fn list_databases(state: State<'_, AppState>) -> Result<DatabaseListDto, IpcError> {
    Ok(backend(&state).await?.ask(ListDatabases {}).await?)
}

/// `GetPlanDetail`: the side panel of a resource.
#[tauri::command]
#[specta::specta]
pub async fn get_plan_detail(
    state: State<'_, AppState>,
    plan_id: String,
) -> Result<PlanDetailDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetPlanDetail { plan_id })
        .await?)
}

/// `CreatePlan`. Resolves with the new plan id.
#[tauri::command]
#[specta::specta]
pub async fn create_plan(
    state: State<'_, AppState>,
    input: CreatePlan,
) -> Result<String, IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?.to_string())
}

/// `UpdatePlan` (the resource of a plan never changes).
#[tauri::command]
#[specta::specta]
pub async fn update_plan(state: State<'_, AppState>, input: UpdatePlan) -> Result<(), IpcError> {
    Ok(backend(&state).await?.dispatch(input).await?)
}

/// `ChangeRetention`.
#[tauri::command]
#[specta::specta]
pub async fn change_retention(
    state: State<'_, AppState>,
    plan_id: String,
    retention: RetentionInput,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(ChangeRetention { plan_id, retention })
        .await?)
}

/// `EnablePlan`.
#[tauri::command]
#[specta::specta]
pub async fn enable_plan(state: State<'_, AppState>, plan_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(EnablePlan { plan_id })
        .await?)
}

/// `DisablePlan`.
#[tauri::command]
#[specta::specta]
pub async fn disable_plan(state: State<'_, AppState>, plan_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DisablePlan { plan_id })
        .await?)
}

/// `DeletePlan`: its versions stay in the repository and in the registry.
#[tauri::command]
#[specta::specta]
pub async fn delete_plan(state: State<'_, AppState>, plan_id: String) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DeletePlan { plan_id })
        .await?)
}

/// `PreviewSchedule`: label and next fires (default 5).
#[tauri::command]
#[specta::specta]
pub async fn preview_schedule(
    state: State<'_, AppState>,
    schedule: ScheduleInput,
    count: Option<u32>,
) -> Result<SchedulePreviewDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(PreviewSchedule { schedule, count })
        .await?)
}

/// `PreviewRetention`: what a policy would keep among the versions of a plan.
#[tauri::command]
#[specta::specta]
pub async fn preview_retention(
    state: State<'_, AppState>,
    plan_id: String,
    retention: RetentionInput,
) -> Result<RetentionPreviewDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(PreviewRetention { plan_id, retention })
        .await?)
}

/// `DuplicatePlan`: a disabled copy of a task. Resolves with the id of the copy.
#[tauri::command]
#[specta::specta]
pub async fn duplicate_plan(
    state: State<'_, AppState>,
    plan_id: String,
) -> Result<String, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(DuplicatePlan { plan_id })
        .await?
        .to_string())
}

/// `GetPlan`: the stored definition of a task (edit form).
#[tauri::command]
#[specta::specta]
pub async fn get_plan(
    state: State<'_, AppState>,
    plan_id: String,
) -> Result<PlanDefinitionDto, IpcError> {
    Ok(backend(&state).await?.ask(GetPlan { plan_id }).await?)
}
