//! Interface preferences (SDD §14.3 "Disposición personal", §15): the personal layout of the
//! schematic, one JSON object per layout mode.

use arka_application::ui_prefs::commands::SetUiPreferences;
use arka_application::ui_prefs::queries::GetUiPreferences;
use tauri::State;

use super::{AppState, IpcError, backend};

/// `GetUiPreferences`: the stored JSON of `key` (`null`: never saved).
#[tauri::command]
#[specta::specta]
pub async fn get_ui_preferences(
    state: State<'_, AppState>,
    key: String,
) -> Result<Option<String>, IpcError> {
    Ok(backend(&state).await?.ask(GetUiPreferences { key }).await?)
}

/// `SetUiPreferences`: replaces the JSON of `key` (`null`: forgets it).
#[tauri::command]
#[specta::specta]
pub async fn set_ui_preferences(
    state: State<'_, AppState>,
    key: String,
    value: Option<String>,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(SetUiPreferences { key, value })
        .await?)
}
