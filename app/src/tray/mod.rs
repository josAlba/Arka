//! Arka in the background (SDD §14.15, RF-48): the menu bar icon (notification area on
//! Windows, system tray on Linux), its quick panel and its native menu.
//!
//! - [`icon`]: the ship, rendered in Rust per state (template image on macOS).
//! - [`state`]: which state wins and the texts (tooltip, status line).
//! - [`controller`]: [`controller::drive`] keeps the icon (a still image per state) and the
//!   menu in step with `GetTrayStatus`.
//! - [`panel`]: the quick panel window (`tray-panel`), anchored to the icon.
//! - [`pause`]: the choices of "Pausar copias ▸".
//! - [`quit`]: "Salir de Arka" with copies in progress.
//!
//! Clicks: the left one opens the quick panel (macOS and Windows; Linux only reports menus,
//! so there the left click opens the menu); the right one (and ⌃-click on macOS) opens the
//! native menu. If the panel cannot be created, the left click falls back to the menu.

pub mod controller;
pub mod icon;
pub mod panel;
pub mod pause;
pub mod quit;
pub mod state;

use arka_time::{TimeZone, Timestamp};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arka_application::AppError;
use arka_application::background::commands::{PauseSchedule, ResumeSchedule};
use arka_application::background::dto::TrayStatusDto;
use arka_application::background::queries::GetTrayStatus;
use arka_application::ops::dto::{AppNavigateDto, NotificationTargetDto};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

pub use controller::{StatusSource, TrayEmitter, TraySurface, drive};
pub use icon::{Glyph, ICON_SIZE, MenuBar, TEMPLATE_ICON};

use self::panel::{Anchor, PANEL_WINDOW, PanelState, Rect};
use self::pause::{PauseChoice, pause_until};
use self::state::TrayView;
use crate::events::UiEvent;
use crate::wiring::Backend;

const ID_OPEN: &str = "open";
const ID_STATUS: &str = "status";
const ID_RUN_ALL: &str = "run_all";
const ID_PAUSE: &str = "pause";
const ID_PAUSE_HOUR: &str = "pause_hour";
const ID_PAUSE_TOMORROW: &str = "pause_tomorrow";
const ID_PAUSE_RESUMED: &str = "pause_until_resumed";
const ID_RESUME: &str = "resume";
const ID_NOTIFICATIONS: &str = "notifications";
const ID_UPDATES: &str = "updates";
const ID_LOGIN: &str = "launch_at_login";
const ID_QUIT: &str = "quit";

/// The tray icon and the menu items that change.
pub struct Tray<R: Runtime> {
    icon: TrayIcon<R>,
    status: MenuItem<R>,
    pause: Submenu<R>,
    resume: MenuItem<R>,
    notifications: MenuItem<R>,
    updates: MenuItem<R>,
    login: CheckMenuItem<R>,
}

/// Managed by Tauri: the events of the tray (the IPC commands refresh it).
pub struct TrayEvents(pub Arc<TrayEmitter>);

/// "Esperar a que terminen" was chosen: Arka quits once nothing is in progress.
static WAITING_TO_QUIT: AtomicBool = AtomicBool::new(false);

/// "Esperar a que terminen" was chosen in "Salir de Arka".
pub fn waiting_to_quit() -> bool {
    WAITING_TO_QUIT.load(Ordering::SeqCst)
}

/// The image of `glyph` for this platform and whether it is a template (macOS).
fn image(glyph: Glyph, bar: Option<MenuBar>) -> (Image<'static>, bool) {
    let (rgba, template) = icon::native(glyph, bar.unwrap_or_default());
    (Image::new_owned(rgba, ICON_SIZE, ICON_SIZE), template)
}

/// Creates the tray (the backend may still be starting).
pub fn install<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Tray<R>> {
    app.manage(PanelState::default());
    let open = MenuItem::with_id(app, ID_OPEN, "Abrir Arka", true, None::<&str>)?;
    let status = MenuItem::with_id(app, ID_STATUS, "Arrancando…", false, None::<&str>)?;
    let run_all = MenuItem::with_id(app, ID_RUN_ALL, "Copiar todo ahora", true, None::<&str>)?;
    let hour = MenuItem::with_id(app, ID_PAUSE_HOUR, "Durante 1 hora", true, None::<&str>)?;
    let tomorrow = MenuItem::with_id(
        app,
        ID_PAUSE_TOMORROW,
        format!("Hasta mañana a las {:02}:00", pause::TOMORROW_HOUR),
        true,
        None::<&str>,
    )?;
    let resumed = MenuItem::with_id(
        app,
        ID_PAUSE_RESUMED,
        "Hasta que las reanude",
        true,
        None::<&str>,
    )?;
    let resume = MenuItem::with_id(app, ID_RESUME, "Reanudar copias", false, None::<&str>)?;
    let pause = Submenu::with_id_and_items(
        app,
        ID_PAUSE,
        "Pausar copias",
        true,
        &[
            &hour,
            &tomorrow,
            &resumed,
            &PredefinedMenuItem::separator(app)?,
            &resume,
        ],
    )?;
    let notifications =
        MenuItem::with_id(app, ID_NOTIFICATIONS, "Notificaciones", true, None::<&str>)?;
    let updates = MenuItem::with_id(
        app,
        ID_UPDATES,
        "Buscar actualizaciones…",
        true,
        None::<&str>,
    )?;
    let login = CheckMenuItem::with_id(
        app,
        ID_LOGIN,
        "Iniciar con la sesión",
        true,
        crate::power::launch_at_login(app).unwrap_or(false),
        None::<&str>,
    )?;
    let quit = MenuItem::with_id(app, ID_QUIT, "Salir de Arka", true, Some("CmdOrCtrl+Q"))?;
    let menu = Menu::with_items(
        app,
        &[
            &open,
            &PredefinedMenuItem::separator(app)?,
            &status,
            &run_all,
            &pause,
            &notifications,
            &PredefinedMenuItem::separator(app)?,
            &login,
            &updates,
            &PredefinedMenuItem::separator(app)?,
            &quit,
        ],
    )?;
    let popup = menu.clone();
    let login_item = login.clone();
    let (idle, template) = image(Glyph::Idle, None);
    let icon = TrayIconBuilder::with_id("arka")
        .icon(idle)
        .icon_as_template(template)
        .tooltip("Arka")
        .menu(&menu)
        // Linux only reports menus: there the left click opens it too.
        .show_menu_on_left_click(cfg!(target_os = "linux"))
        .on_tray_icon_event(move |tray, event| {
            if let TrayIconEvent::Click { button_state, .. } = &event
                && *button_state == MouseButtonState::Down
            {
                // The check mark reads the real state of the login item before the menu opens.
                refresh_login_item(tray.app_handle(), &login_item);
            }
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                rect,
                ..
            } = event
            {
                if cfg!(target_os = "linux") {
                    return;
                }
                let app = tray.app_handle();
                if control_pressed() {
                    popup_menu(app, &popup);
                    return;
                }
                // `tray-icon` reports the rect in physical pixels (the scale of the monitor of
                // the icon), so the factor given here is not used.
                let p = rect.position.to_physical::<f64>(1.0);
                let s = rect.size.to_physical::<f64>(1.0);
                let icon = Rect::new(p.x, p.y, s.width, s.height);
                if let Err(e) = toggle_panel(app, icon) {
                    tracing::warn!(error = %e, "quick panel not available; the left click opens the menu");
                    let _ = tray.set_show_menu_on_left_click(true);
                    popup_menu(app, &popup);
                }
            }
        })
        .on_menu_event(|app, event| on_menu(app, event.id().as_ref()))
        .build(app)?;
    Ok(Tray {
        icon,
        status,
        pause,
        resume,
        notifications,
        updates,
        login,
    })
}

fn refresh_login_item<R: Runtime>(app: &AppHandle<R>, item: &CheckMenuItem<R>) {
    match crate::power::launch_at_login(app) {
        Ok(on) => {
            let _ = item.set_checked(on);
            let _ = item.set_enabled(true);
        }
        // A managed or sandboxed system: the item says why it cannot change.
        Err(e) => {
            tracing::debug!(error = %e.details, "login item not readable");
            let _ = item.set_enabled(false);
        }
    }
}

/// ⌃-click on macOS opens the menu (the system does not turn it into a right click for the
/// status item view).
fn control_pressed() -> bool {
    #[cfg(target_os = "macos")]
    {
        use objc2_app_kit::{NSEvent, NSEventModifierFlags};
        NSEvent::modifierFlags_class().contains(NSEventModifierFlags::Control)
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

/// The menu at the pointer (⌃-click, or when the panel is not available).
fn popup_menu<R: Runtime>(app: &AppHandle<R>, menu: &Menu<R>) {
    let window = app
        .get_webview_window(PANEL_WINDOW)
        .or_else(|| app.get_webview_window(crate::power::MAIN_WINDOW));
    if let Some(window) = window
        && let Err(e) = window.popup_menu(menu)
    {
        tracing::debug!(error = %e, "tray menu not shown");
    }
}

fn on_menu<R: Runtime>(app: &AppHandle<R>, id: &str) {
    match id {
        ID_OPEN => crate::power::show_main_window(app),
        ID_RUN_ALL => run_all_now(app),
        ID_PAUSE_HOUR => set_pause(app, Some(PauseChoice::OneHour)),
        ID_PAUSE_TOMORROW => set_pause(app, Some(PauseChoice::UntilTomorrow)),
        ID_PAUSE_RESUMED => set_pause(app, Some(PauseChoice::UntilResumed)),
        ID_RESUME => set_pause(app, None),
        ID_NOTIFICATIONS => open_main_window(app, Some(NotificationTargetDto::Alerts)),
        ID_UPDATES => crate::updates::open_from_menu(app),
        ID_LOGIN => toggle_login(app),
        ID_QUIT => request_quit(app),
        _ => {}
    }
}

fn toggle_login<R: Runtime>(app: &AppHandle<R>) {
    // The plugin is the truth: never a cached copy.
    let result = crate::power::launch_at_login(app)
        .and_then(|on| crate::power::set_launch_at_login(app, !on));
    if let Err(e) = result {
        tracing::warn!(error = %e.details, "login item not changed");
    }
    if let Some(events) = app.try_state::<TrayEvents>() {
        events.0.refresh();
    }
    if let Some(backend) = crate::app::backend_of(app) {
        backend.settings_changed();
    }
}

fn run_all_now<R: Runtime>(app: &AppHandle<R>) {
    let Some(backend) = crate::app::backend_of(app) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        match backend.run_all_now().await {
            Ok(n) => tracing::info!(queued = n, "copy all now"),
            Err(e) => tracing::warn!(error = %e, "copy all now failed"),
        }
    });
}

/// `PauseSchedule` (a choice) or `ResumeSchedule` (`None`).
fn set_pause<R: Runtime>(app: &AppHandle<R>, choice: Option<PauseChoice>) {
    let Some(backend) = crate::app::backend_of(app) else {
        return;
    };
    tauri::async_runtime::spawn(async move {
        let result = match choice {
            Some(choice) => {
                backend
                    .dispatch(PauseSchedule {
                        until: pause_until(
                            choice,
                            &Timestamp::now().to_zoned_datetime(TimeZone::system()),
                        )
                        .map(arka_application::dto::timestamp),
                    })
                    .await
            }
            None => backend.dispatch(ResumeSchedule).await.map(drop),
        };
        match result {
            Ok(()) => backend.pause_changed(),
            Err(e) => tracing::warn!(error = %e, "pause not changed"),
        }
    });
}

/// Shows and focuses the main window and opens `target` in it (`app://navigate`).
pub fn open_main_window<R: Runtime>(app: &AppHandle<R>, target: Option<NotificationTargetDto>) {
    hide_panel(app);
    crate::power::show_main_window(app);
    if let Some(target) = target {
        crate::app::emit_to_ui(app, UiEvent::AppNavigate(AppNavigateDto { target }));
    }
}

// --- Quick panel ---------------------------------------------------------------------------

/// The panel window, created once (hidden).
fn panel_window<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<tauri::WebviewWindow<R>> {
    if let Some(window) = app.get_webview_window(PANEL_WINDOW) {
        return Ok(window);
    }
    WebviewWindowBuilder::new(app, PANEL_WINDOW, WebviewUrl::App("index.html".into()))
        .title("Arka")
        .inner_size(panel::PANEL_WIDTH, panel::DEFAULT_HEIGHT)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .decorations(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible_on_all_workspaces(true)
        .shadow(true)
        .visible(false)
        .focused(true)
        // The same Vite app renders the panel route (`features/tray`).
        .initialization_script("window.__ARKA_VIEW__ = 'tray';")
        .build()
}

/// Opens the panel under `icon` (physical rect), or hides it if it is open.
fn toggle_panel<R: Runtime>(app: &AppHandle<R>, icon: Rect) -> tauri::Result<()> {
    let state = app.state::<PanelState>();
    let window = panel_window(app)?;
    if window.is_visible().unwrap_or(false) || state.just_hidden() {
        let _ = window.hide();
        return Ok(());
    }
    let Some(monitor) = monitor_of_icon(app, icon)? else {
        return Err(tauri::Error::WindowNotFound);
    };
    let (mp, ms) = (monitor.position(), monitor.size());
    let wa = monitor.work_area();
    let anchor = Anchor {
        icon,
        monitor: Rect::new(
            f64::from(mp.x),
            f64::from(mp.y),
            f64::from(ms.width),
            f64::from(ms.height),
        ),
        work: Rect::new(
            f64::from(wa.position.x),
            f64::from(wa.position.y),
            f64::from(wa.size.width),
            f64::from(wa.size.height),
        ),
        scale: panel::sane_scale(monitor.scale_factor()),
        height: state.anchor().map_or(panel::DEFAULT_HEIGHT, |a| a.height),
    };
    state.set_anchor(anchor);
    position_panel(&window, &anchor)?;
    window.show()?;
    window.set_focus()?;
    // The panel refetches when it is shown.
    crate::app::emit_to_ui(
        app,
        UiEvent::ReadModelInvalidated(arka_application::dto::ReadModelInvalidatedEvent {
            keys: vec![vec!["tray".to_owned()]],
        }),
    );
    Ok(())
}

/// The monitor that shows the icon (its rect is in that monitor's physical pixels), or the
/// primary one.
///
/// `monitor_from_point` does not take the same units everywhere: physical pixels on Windows,
/// but points on macOS (`CGDisplayBounds`) — giving it the physical rect of a 2× screen found
/// another display (or none), whose scale then sized the panel. On macOS the click is looked
/// up where the pointer is, in points.
fn monitor_of_icon<R: Runtime>(
    app: &AppHandle<R>,
    icon: Rect,
) -> tauri::Result<Option<tauri::Monitor>> {
    #[cfg(target_os = "macos")]
    let found = {
        let _ = icon;
        match (pointer_in_points(), app.primary_monitor()?) {
            (Some((x, y)), Some(primary)) => {
                // `NSEvent.mouseLocation` counts up from the bottom of the main display;
                // `CGDisplayBounds` down from its top.
                let main_height =
                    f64::from(primary.size().height) / panel::sane_scale(primary.scale_factor());
                app.monitor_from_point(x, main_height - y)?
            }
            _ => None,
        }
    };
    #[cfg(not(target_os = "macos"))]
    let found = app.monitor_from_point(icon.x + icon.w / 2.0, icon.y + icon.h / 2.0)?;
    match found {
        Some(monitor) => Ok(Some(monitor)),
        None => app.primary_monitor(),
    }
}

/// The pointer in global points, origin at the bottom-left of the main display (macOS).
#[cfg(target_os = "macos")]
fn pointer_in_points() -> Option<(f64, f64)> {
    let point = objc2_app_kit::NSEvent::mouseLocation();
    (point.x.is_finite() && point.y.is_finite()).then_some((point.x, point.y))
}

/// Moves and sizes the window. The size is logical everywhere (the content is laid out in CSS
/// px); the position is in the units of the platform's screen coordinates, both computed with
/// the scale of the monitor of the icon (see `panel::placement`).
fn position_panel<R: Runtime>(
    window: &tauri::WebviewWindow<R>,
    anchor: &Anchor,
) -> tauri::Result<()> {
    let p = panel::placement(anchor);
    if cfg!(target_os = "windows") {
        // Physical screen coordinates. Moving first lets Windows rescale the window to the DPI
        // of the new monitor before it gets its size, and the second move undoes any shift of
        // that rescale.
        let at = tauri::PhysicalPosition::new(p.physical.0, p.physical.1);
        window.set_position(at)?;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        window.set_size(tauri::PhysicalSize::new(
            p.physical_size.0.round() as u32,
            p.physical_size.1.round() as u32,
        ))?;
        window.set_position(at)?;
    } else {
        // macOS (points) and Linux (GTK logical pixels).
        window.set_size(tauri::LogicalSize::new(p.logical_size.0, p.logical_size.1))?;
        window.set_position(tauri::LogicalPosition::new(p.logical.0, p.logical.1))?;
    }
    Ok(())
}

/// The content of the panel measured `height` (logical): resize it, keeping its anchor.
pub fn resize_panel<R: Runtime>(app: &AppHandle<R>, height: f64) {
    let state = app.state::<PanelState>();
    let Some(mut anchor) = state.anchor() else {
        return;
    };
    anchor.height = panel::logical_size(height).1;
    state.set_anchor(anchor);
    if let Some(window) = app.get_webview_window(PANEL_WINDOW)
        && let Err(e) = position_panel(&window, &anchor)
    {
        tracing::debug!(error = %e, "quick panel not resized");
    }
}

pub fn hide_panel<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(PANEL_WINDOW) {
        let _ = window.hide();
    }
}

/// The panel lost the focus: it closes (SDD §14.15).
pub fn panel_blurred<R: Runtime>(app: &AppHandle<R>) {
    if let Some(window) = app.get_webview_window(PANEL_WINDOW)
        && window.is_visible().unwrap_or(false)
    {
        let _ = window.hide();
        app.state::<PanelState>().hidden_now();
    }
}

// --- Quit ----------------------------------------------------------------------------------

/// "Salir de Arka": quits at once when idle; otherwise asks (native dialog: it works with the
/// window hidden) whether to wait, cancel the copies or go back.
pub fn request_quit<R: Runtime>(app: &AppHandle<R>) {
    let Some(backend) = crate::app::backend_of(app) else {
        crate::app::request_exit(app);
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let (runs, restores) = backend.active_work().await;
        match quit::on_quit(runs, restores) {
            quit::QuitAction::Ask(question) => ask_quit(&app, backend, &question),
            _ => crate::app::request_exit(&app),
        }
    });
}

fn ask_quit<R: Runtime>(app: &AppHandle<R>, backend: Arc<Backend>, question: &str) {
    let handle = app.clone();
    ask_about_work(
        app,
        "Salir de Arka",
        question,
        move |choice| match quit::after(choice) {
            quit::QuitAction::WaitThenExit => wait_then_exit(&handle, backend),
            quit::QuitAction::CancelThenExit => crate::app::request_exit(&handle),
            _ => {}
        },
    );
}

/// The native question about the copies in progress (wait, cancel them or go back), also
/// asked before an update.
pub fn ask_about_work<R: Runtime>(
    app: &AppHandle<R>,
    title: &str,
    question: &str,
    answer: impl FnOnce(quit::QuitChoice) + Send + 'static,
) {
    use tauri_plugin_dialog::{
        DialogExt, MessageDialogButtons, MessageDialogKind, MessageDialogResult,
    };
    app.dialog()
        .message(question)
        .title(title)
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::YesNoCancelCustom(
            quit::WAIT.to_owned(),
            quit::CANCEL.to_owned(),
            quit::BACK.to_owned(),
        ))
        .show_with_result(move |result| {
            let label = match &result {
                MessageDialogResult::Custom(label) => Some(label.as_str()),
                MessageDialogResult::Yes => Some(quit::WAIT),
                MessageDialogResult::No => Some(quit::CANCEL),
                _ => None,
            };
            answer(quit::choice_from_label(label));
        });
}

/// No new scheduled copies; quit when the ones in progress end.
fn wait_then_exit<R: Runtime>(app: &AppHandle<R>, backend: Arc<Backend>) {
    backend.scheduler().suspend();
    if WAITING_TO_QUIT.swap(true, Ordering::SeqCst) {
        return;
    }
    tracing::info!("quitting once the copies in progress end");
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            let (runs, restores) = backend.active_work().await;
            if quit::done_waiting(runs, restores) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        crate::app::request_exit(&app);
    });
}

// --- Controller ----------------------------------------------------------------------------

impl StatusSource for Arc<Backend> {
    async fn tray_status(&self) -> Result<TrayStatusDto, AppError> {
        self.ask(GetTrayStatus).await
    }

    fn is_stopped(&self) -> bool {
        Backend::is_stopped(self)
    }
}

/// The real tray with its pre-rendered images.
struct TauriSurface<R: Runtime> {
    app: AppHandle<R>,
    tray: Tray<R>,
}

impl<R: Runtime> TraySurface for TauriSurface<R> {
    fn update(&self, view: &TrayView) {
        let tooltip = if WAITING_TO_QUIT.load(Ordering::SeqCst) {
            format!("{} · saldrá al terminar", view.tooltip)
        } else {
            view.tooltip.clone()
        };
        let _ = self.tray.icon.set_tooltip(Some(tooltip));
        let _ = self.tray.status.set_text(&view.status);
        let _ = self.tray.notifications.set_text(if view.open_alerts > 0 {
            format!("Notificaciones ({})", view.open_alerts)
        } else {
            "Notificaciones".to_owned()
        });
        let _ = self.tray.resume.set_enabled(view.paused);
        let _ = self.tray.pause.set_text(if view.paused {
            "Copias en pausa"
        } else {
            "Pausar copias"
        });
        let _ = self
            .tray
            .updates
            .set_text(crate::updates::menu_text(&self.app));
        refresh_login_item(&self.app, &self.tray.login);
    }

    fn show(&self, glyph: Glyph, bar: Option<MenuBar>) {
        let (image, template) = image(glyph, bar);
        // Image and template flag at once (macOS): set one after the other they flicker.
        if let Err(e) = self
            .tray
            .icon
            .set_icon_with_as_template(Some(image), template)
        {
            tracing::debug!(error = %e, ?glyph, "tray icon not changed");
        }
    }

    fn menu_bar(&self) -> Option<MenuBar> {
        menu_bar_of(&self.tray.icon)
    }
}

/// The appearance of the menu bar the icon sits in (macOS): the effective appearance of the
/// status item button, which follows the system theme and, with a translucent menu bar, the
/// wallpaper behind it. `None` elsewhere (the icon does not depend on it) or if unknown.
fn menu_bar_of<R: Runtime>(icon: &TrayIcon<R>) -> Option<MenuBar> {
    #[cfg(target_os = "macos")]
    {
        icon.with_inner_tray_icon(|inner| {
            use objc2_app_kit::NSAppearanceCustomization as _;
            let mtm = objc2::MainThreadMarker::new()?;
            let button = inner.ns_status_item()?.button(mtm)?;
            let name = button.effectiveAppearance().name().to_string();
            // Every dark appearance says so: `DarkAqua`, `VibrantDark` and their
            // high-contrast variants.
            Some(if name.contains("Dark") {
                MenuBar::Dark
            } else {
                MenuBar::Light
            })
        })
        .ok()
        .flatten()
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = icon;
        None
    }
}

/// Keeps the tray in step with the backend until it stops.
pub fn spawn_controller<R: Runtime>(
    app: &AppHandle<R>,
    tray: Tray<R>,
    backend: Arc<Backend>,
    events: Arc<TrayEmitter>,
) {
    let surface = TauriSurface {
        app: app.clone(),
        tray,
    };
    tauri::async_runtime::spawn(drive(backend, surface, events));
}

/// The first time the window is closed, a system notification says that Arka keeps copying
/// from the menu bar (once, ever).
pub fn close_hint<R: Runtime>(app: &AppHandle<R>) {
    let Some(backend) = crate::app::backend_of(app) else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        match backend.background().take_close_hint().await {
            Ok(true) => {
                let (title, body) = close_hint_text();
                if let Err(e) = crate::app::show_system_notification(&app, title, body) {
                    tracing::debug!(error = %e, "close hint not shown");
                }
            }
            Ok(false) => {}
            Err(e) => tracing::debug!(error = %e, "close hint unknown"),
        }
    });
}

/// The hint in the words of each system.
#[must_use]
pub const fn close_hint_text() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") {
        (
            "Arka sigue copiando desde la barra de menús",
            "Ábrela desde el barco de la barra de menús cuando la necesites.",
        )
    } else if cfg!(target_os = "windows") {
        (
            "Arka sigue copiando desde el área de notificación",
            "Ábrela desde el barco junto al reloj; si no lo ves, está en la flecha «^».",
        )
    } else {
        (
            "Arka sigue copiando desde la bandeja del sistema",
            "Ábrela desde el barco de la bandeja cuando la necesites.",
        )
    }
}

/// Emitter used by the IPC: refreshes the tray (pause, login item, settings).
pub fn refresh<R: Runtime>(app: &AppHandle<R>) {
    if let Some(events) = app.try_state::<TrayEvents>() {
        events.0.refresh();
    }
}
