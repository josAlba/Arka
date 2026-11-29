//! Charts (SDD §9.3, §14.3): the history of a task and the growth of a destination.

use arka_application::stats::dto::{PlanStatsDto, StatsRangeDto, StorageGrowthDto};
use arka_application::stats::queries::{GetPlanStats, GetStorageGrowth};
use tauri::State;

use super::{AppState, IpcError, backend};

/// `GetPlanStats`: the finished runs of a task in a window (30 d, 90 d or 1 year) and their
/// summary.
#[tauri::command]
#[specta::specta]
pub async fn get_plan_stats(
    state: State<'_, AppState>,
    plan_id: String,
    range: StatsRangeDto,
) -> Result<PlanStatsDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetPlanStats { plan_id, range })
        .await?)
}

/// `GetStorageGrowth`: what Arka keeps in a destination (`null`: *Este Mac*) day by day,
/// what each task keeps there now and when it fills up at the current pace.
#[tauri::command]
#[specta::specta]
pub async fn get_storage_growth(
    state: State<'_, AppState>,
    destination_id: Option<String>,
    range: StatsRangeDto,
) -> Result<StorageGrowthDto, IpcError> {
    Ok(backend(&state)
        .await?
        .ask(GetStorageGrowth {
            destination_id,
            range,
        })
        .await?)
}
