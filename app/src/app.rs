//! The Tauri application: plugins, IPC, window, menu bar and the backend life cycle.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{AppHandle, Emitter, Manager, RunEvent, Runtime, WindowEvent};

use crate::events::{FanoutEmitter, UiEmitter, UiEvent};
use crate::ipc::{AppState, specta_builder};
use crate::power::{MAIN_WINDOW, show_main_window, started_hidden};
use crate::tray::{self, TrayEmitter, TrayEvents};
use crate::wiring::{AppPaths, Backend, BackendConfig};

/// Set once the ordered shutdown has started.
static EXITING: AtomicBool = AtomicBool::new(false);

/// Emits the UI events to every webview.
struct TauriEmitter<R: Runtime>(AppHandle<R>);

impl<R: Runtime> UiEmitter for TauriEmitter<R> {
    fn emit(&self, event: UiEvent) {
        match event.payload() {
            Ok(payload) => {
                if let Err(e) = self.0.emit(event.name(), payload) {
                    tracing::debug!(event = event.name(), error = %e, "event not delivered");
                }
            }
            Err(e) => tracing::error!(event = event.name(), error = %e, "event not serializable"),
        }
    }
}

/// System notifications through `tauri-plugin-notification`.
struct TauriNotifications<R: Runtime>(AppHandle<R>);

impl<R: Runtime> crate::ops_runtime::SystemNotifications for TauriNotifications<R> {
    fn show(&self, id: i32, title: &str, body: &str) -> Result<(), String> {
        use tauri_plugin_notification::NotificationExt;
        self.0
            .notification()
            .builder()
            .id(id)
            .title(title)
            .body(body)
            .show()
            .map_err(|e| e.to_string())
    }
}

/// A click on a system notification shows the window and opens the detail it is about
/// (`app://navigate`).
fn listen_to_notification_clicks<R: Runtime>(app: &AppHandle<R>) {
    use tauri_plugin_notification::NotificationExt;
    let handle = app.clone();
    let registered = app.notification().on_action(move |action| {
        if action.action_id() != "tap" {
            return;
        }
        let Some(id) = action.notification().map(|n| n.id()) else {
            show_main_window(&handle);
            return;
        };
        let target = backend_of(&handle).and_then(|b| b.ops().targets.take(id));
        show_main_window(&handle);
        if let Some(target) = target {
            let event = UiEvent::AppNavigate(arka_application::ops::dto::AppNavigateDto {
                target: target.into(),
            });
            TauriEmitter(handle.clone()).emit(event);
        }
    });
    if let Err(e) = registered {
        tracing::warn!(error = %e, "notification clicks are not reported");
    }
}

/// Emits a UI event to every webview (the main window and the quick panel).
pub fn emit_to_ui<R: Runtime>(app: &AppHandle<R>, event: UiEvent) {
    TauriEmitter(app.clone()).emit(event);
}

/// A system notification outside the notification centre (the first-close hint).
pub fn show_system_notification<R: Runtime>(
    app: &AppHandle<R>,
    title: &str,
    body: &str,
) -> Result<(), String> {
    use crate::ops_runtime::SystemNotifications;
    TauriNotifications(app.clone()).show(0, title, body)
}

/// The backend, once started.
pub fn backend_of<R: Runtime>(app: &AppHandle<R>) -> Option<Arc<Backend>> {
    app.try_state::<AppState>().and_then(|s| s.get())
}

/// "Salir": ordered shutdown of the backend, then exit.
pub fn request_exit<R: Runtime>(app: &AppHandle<R>) {
    if EXITING.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Some(backend) = backend_of(&app) {
            backend.shutdown().await;
        }
        app.exit(0);
    });
}

/// The ordered shutdown of an update: from here on nothing asks before closing. `false` if
/// Arka was already closing.
pub async fn shutdown_for_update<R: Runtime>(app: &AppHandle<R>) -> bool {
    if EXITING.swap(true, Ordering::SeqCst) {
        return false;
    }
    if let Some(backend) = backend_of(app) {
        backend.shutdown().await;
    }
    true
}

/// The settings of the background life: the Dock icon (macOS) and, when the login item
/// started Arka, whether the window opens too.
async fn apply_background_settings<R: Runtime>(
    app: &AppHandle<R>,
    backend: &Backend,
    started_hidden: bool,
) {
    use arka_application::ports::SettingsRepository as _;
    match backend.persistence().settings.get().await {
        Ok(settings) => {
            crate::power::set_dock_icon(app, settings.dock_icon);
            if started_hidden && settings.open_window_at_login {
                show_main_window(app);
            }
        }
        Err(e) => tracing::warn!(error = %e, "background settings not read"),
    }
}

/// Runs the app until "Salir".
pub fn run() {
    let paths = AppPaths::standard();
    let _logs = crate::logging::init(&paths.logs_dir);
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        data_dir = %paths.data_dir.display(),
        repository = %paths.repository_root.display(),
        "Arka starting"
    );

    let specta = specta_builder();
    let tray_events = Arc::new(TrayEmitter::new());
    let state = AppState::new(paths.clone());
    // An update restarts Arka as it was: with the window or only in the menu bar.
    let after_update = crate::updates::take_restart_mode(&paths.data_dir);

    let app = tauri::Builder::default()
        // Must be the first plugin: a second launch focuses this instance and exits.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            show_main_window(app);
        }))
        .plugin(crate::power::autostart_plugin())
        // System notifications (RF-21) and the save dialog of "Exportar…".
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        // Signed updates (SDD §16.3), driven from `crate::updates`.
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(crate::updates::Updates::new(&paths.data_dir))
        .manage(state)
        .manage(TrayEvents(tray_events.clone()))
        .invoke_handler(specta.invoke_handler())
        .register_asynchronous_uri_scheme_protocol(
            crate::ipc::appearance::IMAGE_SCHEME,
            crate::ipc::appearance::image_protocol,
        )
        .setup(move |app| {
            specta.mount_events(app);
            let handle = app.handle().clone();
            listen_to_notification_clicks(&handle);
            let tray = tray::install(&handle)?;
            let hidden = after_update.map_or_else(started_hidden, |window| !window);
            let at_login = hidden && after_update.is_none();
            if hidden {
                // The login item: only the icon (no Dock, no ⌘⇥) until the settings are read.
                crate::power::started_in_background(&handle);
            } else {
                show_main_window(&handle);
            }
            tauri::async_runtime::spawn(async move {
                let emitter = FanoutEmitter(vec![
                    Arc::new(TauriEmitter(handle.clone())),
                    tray_events.clone(),
                ]);
                let mut config = BackendConfig::standard(&paths, Arc::new(emitter));
                config.notifications = Some(Arc::new(TauriNotifications(handle.clone())));
                match Backend::start(config).await {
                    Ok(backend) => {
                        let backend = Arc::new(backend);
                        handle.state::<AppState>().set_ready(backend.clone());
                        apply_background_settings(&handle, &backend, at_login).await;
                        tray::spawn_controller(&handle, tray, backend.clone(), tray_events);
                        crate::updates::spawn(&handle, backend);
                    }
                    Err(e) => {
                        tracing::error!(error = %e, "the backend did not start");
                        handle.state::<AppState>().set_failed(e.to_string());
                    }
                }
            });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            // Closing the window keeps Arka in the menu bar (and says so, the first time).
            WindowEvent::CloseRequested { api, .. } if window.label() == MAIN_WINDOW => {
                api.prevent_close();
                crate::power::hide_main_window(window.app_handle());
                tray::close_hint(window.app_handle());
            }
            // The quick panel closes when it loses the focus.
            WindowEvent::Focused(false) if window.label() == tray::panel::PANEL_WINDOW => {
                tray::panel_blurred(window.app_handle());
            }
            _ => {}
        })
        .build(tauri::generate_context!());
    let app = match app {
        Ok(app) => app,
        Err(e) => {
            tracing::error!(error = %e, "Arka could not start");
            std::process::exit(1);
        }
    };
    app.run(|app, event| match event {
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => show_main_window(app),
        RunEvent::ExitRequested { api, code, .. } => {
            if code.is_none() {
                // The last window closed: keep running in the menu bar.
                api.prevent_exit();
            } else if !EXITING.load(Ordering::SeqCst) {
                api.prevent_exit();
                // With copies in progress, ask first (SDD §14.15).
                tray::request_quit(app);
            }
        }
        RunEvent::Exit => {
            // Quit without "Salir" (e.g. the system logs out): cancel what we can without
            // waiting for the tasks that may need this thread to answer, and only wait for the
            // cleanup of the runs, which do not.
            if let Some(backend) = backend_of(app) {
                backend.cancel_all();
                tauri::async_runtime::block_on(
                    backend.stop_runs(std::time::Duration::from_secs(8)),
                );
            }
            tracing::info!("Arka stopped");
        }
        _ => {}
    });
}
