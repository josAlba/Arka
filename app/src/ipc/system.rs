//! Settings, login item and facts about the app.

use arka_application::commands::UpdateSettings;
use arka_application::dto::SettingsDto;
use arka_application::queries::GetSettings;
use serde::Serialize;
use tauri::{AppHandle, State};

use super::{AppState, IpcError, backend};

/// `GetSettings`.
#[tauri::command]
#[specta::specta]
pub async fn get_settings(state: State<'_, AppState>) -> Result<SettingsDto, IpcError> {
    Ok(backend(&state).await?.ask(GetSettings).await?)
}

/// `UpdateSettings`; the executor limits and the repository follow at once. A leading `~`
/// in a path is the home folder (the settings form accepts `~/ArkaBackups`).
#[tauri::command]
#[specta::specta]
pub async fn update_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    input: UpdateSettings,
) -> Result<(), IpcError> {
    let home = arka_infrastructure::repository::home_dir();
    let dock = input.dock_icon;
    let input = expand_home(input, home.to_str());
    backend(&state).await?.update_settings(input).await?;
    // "Mostrar Arka en el Dock" applies at once (macOS).
    if let Some(dock) = dock {
        crate::power::set_dock_icon(&app, dock);
    }
    Ok(())
}

/// Expands `~`, `~/…` and `~\…` in the paths of `UpdateSettings` (nothing else changes).
#[must_use]
pub fn expand_home(mut input: UpdateSettings, home: Option<&str>) -> UpdateSettings {
    let expand = |path: Option<String>| {
        path.map(|p| match (home, p.strip_prefix('~')) {
            (Some(home), Some(rest)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
                format!("{}{rest}", home.trim_end_matches(['/', '\\']))
            }
            _ => p,
        })
    };
    input.repository_root = expand(input.repository_root.take());
    input.staging_dir = expand(input.staging_dir.take());
    input
}

/// Facts about the app (Settings → Diagnóstico).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AppInfoDto {
    pub name: String,
    pub version: String,
    pub identifier: String,
    /// `debug` | `release`.
    pub build: String,
    pub os: String,
    pub data_dir: String,
    pub database_path: String,
    pub logs_dir: String,
    /// Repository root while the settings keep the default.
    pub default_repository_root: String,
    /// Staging folder while the settings keep the default (`SettingsDto.stagingDir = None`).
    pub default_staging_dir: String,
    pub launch_at_login: bool,
}

/// App version, paths and login item.
#[tauri::command]
#[specta::specta]
pub async fn get_app_info(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<AppInfoDto, IpcError> {
    let paths = state.paths();
    let config = app.config();
    Ok(AppInfoDto {
        name: config
            .product_name
            .clone()
            .unwrap_or_else(|| "Arka".to_owned()),
        version: app.package_info().version.to_string(),
        identifier: config.identifier.clone(),
        build: if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
        .to_owned(),
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        data_dir: paths.data_dir.to_string_lossy().into_owned(),
        database_path: paths
            .data_dir
            .join("arka.db")
            .to_string_lossy()
            .into_owned(),
        logs_dir: paths.logs_dir.to_string_lossy().into_owned(),
        default_repository_root: paths.repository_root.to_string_lossy().into_owned(),
        default_staging_dir: paths.staging_root.to_string_lossy().into_owned(),
        launch_at_login: crate::power::launch_at_login(&app).unwrap_or(false),
    })
}

/// Ajustes → Diagnóstico: the app plus the state of the runtime.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticsDto {
    pub app: AppInfoDto,
    pub run_logs_dir: String,
    pub scheduler_running: bool,
    pub repository_mounted: bool,
    pub keychain_available: bool,
    pub pending_outbox: u64,
    pub active_runs: u64,
    pub uptime_s: u64,
}

/// `GetDiagnostics`: app facts and the state of the scheduler, repository, keychain and
/// outbox (composition-root facts, so it is answered here and not by a query handler).
#[tauri::command]
#[specta::specta]
pub async fn get_diagnostics(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<DiagnosticsDto, IpcError> {
    let info = get_app_info(app, state.clone()).await?;
    let d = backend(&state).await?.diagnostics().await;
    Ok(DiagnosticsDto::new(info, d))
}

impl DiagnosticsDto {
    /// The app facts plus the runtime facts of the backend.
    #[must_use]
    pub fn new(info: AppInfoDto, d: crate::wiring::BackendDiagnostics) -> Self {
        Self {
            app: AppInfoDto {
                database_path: d.database_path.to_string_lossy().into_owned(),
                ..info
            },
            run_logs_dir: d.run_logs_dir.to_string_lossy().into_owned(),
            scheduler_running: d.scheduler_running,
            repository_mounted: d.repository_mounted,
            keychain_available: d.keychain_available,
            pending_outbox: d.pending_outbox,
            active_runs: d.active_runs,
            uptime_s: d.uptime_s,
        }
    }
}

/// Whether Arka opens when the user logs in (login item).
#[tauri::command]
#[specta::specta]
pub async fn get_launch_at_login(app: AppHandle) -> Result<bool, IpcError> {
    crate::power::launch_at_login(&app)
}

/// Turns the login item on or off (Ajustes). Arka then starts in the menu bar.
#[tauri::command]
#[specta::specta]
pub async fn set_launch_at_login(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
) -> Result<(), IpcError> {
    crate::power::set_launch_at_login(&app, enabled)?;
    crate::tray::refresh(&app);
    backend(&state).await?.settings_changed();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(repository_root: Option<&str>, staging_dir: Option<&str>) -> UpdateSettings {
        UpdateSettings {
            repository_root: repository_root.map(str::to_owned),
            staging_dir: staging_dir.map(str::to_owned),
            max_concurrent_runs: Some(3),
            max_runs_per_server: None,
            default_min_keep: None,
            ..Default::default()
        }
    }

    #[test]
    fn expands_the_home_folder_in_paths_only() {
        let out = expand_home(paths(Some("~/ArkaBackups"), Some("~")), Some("/Users/ana/"));
        assert_eq!(
            out.repository_root.as_deref(),
            Some("/Users/ana/ArkaBackups")
        );
        assert_eq!(out.staging_dir.as_deref(), Some("/Users/ana"));
        assert_eq!(out.max_concurrent_runs, Some(3));
        let out = expand_home(paths(Some("/Volumes/X"), Some("")), Some("/Users/ana"));
        assert_eq!(out.repository_root.as_deref(), Some("/Volumes/X"));
        assert_eq!(
            out.staging_dir.as_deref(),
            Some(""),
            "empty = default staging"
        );
        let out = expand_home(paths(Some("~other/x"), None), Some("/Users/ana"));
        assert_eq!(out.repository_root.as_deref(), Some("~other/x"));
        assert_eq!(out.staging_dir, None);
        let out = expand_home(paths(Some("~/x"), None), None);
        assert_eq!(out.repository_root.as_deref(), Some("~/x"));
        let out = expand_home(
            paths(Some("~\\Backups"), Some("~/x")),
            Some("C:\\Users\\ana\\"),
        );
        assert_eq!(
            out.repository_root.as_deref(),
            Some("C:\\Users\\ana\\Backups")
        );
        assert_eq!(out.staging_dir.as_deref(), Some("C:\\Users\\ana/x"));
    }
}
