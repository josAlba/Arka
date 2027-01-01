//! Automatic updates of Arka (RF-60, SDD §16.3) over `tauri-plugin-updater`: Arka asks the
//! last release on GitHub (`latest.json`) when it starts and every 24 h, says when there is a
//! newer version and installs it when the user asks (or on its own, if they chose so).
//!
//! - Nothing is installed without a valid signature of Arka's own key (minisign, public key in
//!   `tauri.conf.json`), which also covers the version (`requireSignedVersion`: a tampered
//!   `latest.json` cannot pass an old release off as a new one).
//! - Never in the middle of a copy or a restore: it waits, launching no new scheduled copies,
//!   closes in order and starts again as it was (window or only the menu bar).
//! - On its own, only with the window closed, nothing in progress and no open terminal, and
//!   never again a version whose installation failed or was cancelled.
//!
//! The decisions are pure ([`UpdateState`], [`check_due`], [`may_install_alone`]); the rest
//! drives the plugin.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use arka_application::background::ports::{UpdatePreferences, UpdatePreferencesStore as _};
use arka_application::dto::timestamp;
use arka_application::ops::dto::NotificationTargetDto;
use arka_application::ports::RepoError;
use arka_time::{SignedDuration, Timestamp};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_updater::{Error as UpdaterError, Update, UpdaterExt};
use tokio_util::sync::CancellationToken;

use crate::events::UiEvent;
use crate::tray::quit;
use crate::wiring::Backend;

/// The releases of Arka, for "Novedades".
const RELEASES: &str = "https://github.com/josAlba/Arka/releases";
/// First check after starting: the copies and the window come first.
const FIRST_CHECK: Duration = Duration::from_secs(15);
/// How often the loop looks at the clock (a suspended computer does not count its sleep).
const TICK: Duration = Duration::from_secs(60);
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// A download without data for this long is a dead connection.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const PROGRESS_EVERY: Duration = Duration::from_millis(150);
/// `<data dir>/restart-after-update`: `window` or `hidden`.
const RESTART_FILE: &str = "restart-after-update";
/// An older mark is from an installation that never restarted Arka.
const RESTART_VALID: Duration = Duration::from_secs(15 * 60);

/// Where the update is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum UpdatePhase {
    /// Not checked yet in this session.
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// There is a newer version, not being installed.
    Available,
    Downloading,
    /// Downloaded: waiting for the copies and restores in progress.
    Waiting,
    /// Installing; Arka restarts right after.
    Installing,
}

/// What failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum UpdateFailure {
    /// GitHub did not answer, or its answer was not usable.
    Check,
    Download,
    /// The signature is missing or does not match: nothing was installed.
    Signature,
    Install,
}

/// The last failure, until the next check or attempt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateErrorDto {
    pub kind: UpdateFailure,
    /// Technical reason.
    pub details: String,
}

/// The newer version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AvailableUpdateDto {
    pub version: String,
    /// RFC 3339.
    pub published_at: Option<String>,
}

/// Whether this Arka can replace itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum InstallSupport {
    Yes,
    /// A Linux package: the system asks for the password, so never on its own.
    AsksPassword,
    /// A development build: it can check, not install.
    Development,
}

/// `GetUpdateStatus` and `update://status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatusDto {
    pub current_version: String,
    pub phase: UpdatePhase,
    pub available: Option<AvailableUpdateDto>,
    pub downloaded_bytes: u64,
    /// Unknown if the server does not say it.
    pub total_bytes: Option<u64>,
    pub last_checked_at: Option<String>,
    pub error: Option<UpdateErrorDto>,
    /// "Instalar siempre automáticamente".
    pub automatic: bool,
    pub support: InstallSupport,
}

/// The state machine of the update.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UpdateState {
    phase: UpdatePhase,
    available: Option<AvailableUpdateDto>,
    downloaded: u64,
    total: Option<u64>,
    last_checked_at: Option<Timestamp>,
    error: Option<UpdateErrorDto>,
    automatic: bool,
    /// A version not to install automatically: it failed or was cancelled.
    skipped: Option<String>,
    /// The last check of this session, and whether it got an answer.
    last_attempt: Option<(Timestamp, bool)>,
}

impl UpdateState {
    /// Checking or installing: nothing else may start.
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        matches!(
            self.phase,
            UpdatePhase::Checking
                | UpdatePhase::Downloading
                | UpdatePhase::Waiting
                | UpdatePhase::Installing
        )
    }

    /// The phase with nothing in progress.
    const fn resting(&self) -> UpdatePhase {
        if self.available.is_some() {
            UpdatePhase::Available
        } else if self.last_checked_at.is_some() {
            UpdatePhase::UpToDate
        } else {
            UpdatePhase::Idle
        }
    }

    /// Starts a check. `false` if something is in progress.
    pub fn begin_check(&mut self) -> bool {
        if self.is_busy() {
            return false;
        }
        self.phase = UpdatePhase::Checking;
        true
    }

    /// GitHub answered.
    pub fn checked(&mut self, now: Timestamp, available: Option<AvailableUpdateDto>) {
        self.available = available;
        self.last_checked_at = Some(now);
        self.last_attempt = Some((now, true));
        self.error = None;
        self.phase = self.resting();
    }

    /// The check failed: what was known before stays.
    pub fn check_failed(&mut self, now: Timestamp, details: String) {
        self.last_attempt = Some((now, false));
        self.fail(UpdateFailure::Check, details);
    }

    /// Starts the installation of the available version. `false` if there is none or
    /// something is in progress.
    pub fn begin_install(&mut self) -> bool {
        if self.is_busy() || self.available.is_none() {
            return false;
        }
        self.error = None;
        self.downloaded = 0;
        self.total = None;
        self.phase = UpdatePhase::Downloading;
        true
    }

    /// A chunk of the download.
    pub fn received(&mut self, bytes: u64, total: Option<u64>) {
        self.downloaded += bytes;
        self.total = total;
    }

    pub fn fail(&mut self, kind: UpdateFailure, details: String) {
        self.error = Some(UpdateErrorDto { kind, details });
        self.phase = self.resting();
    }

    /// Cancelled: as before it started.
    pub fn stop(&mut self) {
        self.phase = self.resting();
    }

    /// The status for the UI.
    #[must_use]
    pub fn dto(&self, current_version: String, support: InstallSupport) -> UpdateStatusDto {
        UpdateStatusDto {
            current_version,
            phase: self.phase,
            available: self.available.clone(),
            downloaded_bytes: self.downloaded,
            total_bytes: self.total,
            last_checked_at: self.last_checked_at.map(timestamp),
            error: self.error.clone(),
            automatic: self.automatic,
            support,
        }
    }
}

/// Whether to check now: at the start, 24 h after an answer and 1 h after a failure (also if
/// the clock went back).
#[must_use]
pub fn check_due(last_attempt: Option<(Timestamp, bool)>, now: Timestamp) -> bool {
    let Some((at, answered)) = last_attempt else {
        return true;
    };
    let every = SignedDuration::from_hours(if answered { 24 } else { 1 });
    now < at || now.duration_since(at) >= every
}

/// Whether Arka may install the available version on its own right now. After a failure it
/// waits for the next check instead of insisting every minute, and a version whose
/// installation failed or was cancelled is left to the user.
#[must_use]
pub fn may_install_alone(
    state: &UpdateState,
    support: InstallSupport,
    window_open: bool,
    work_in_progress: bool,
) -> bool {
    state.automatic
        && state.phase == UpdatePhase::Available
        && state.error.is_none()
        && state.available.as_ref().map(|a| &a.version) != state.skipped.as_ref()
        && support == InstallSupport::Yes
        && !window_open
        && !work_in_progress
}

/// Whether the downloaded version may be applied now: the user may have opened the window or
/// a terminal while an automatic update was downloading or waiting.
#[must_use]
fn may_apply(asked: Asked, window_open: bool, terminal_open: bool) -> bool {
    asked == Asked::ByUser || !(window_open || terminal_open)
}

/// Whether there is no copy nor restore in progress other than the ones the user chose to
/// cancel.
fn nothing_new(active: &HashSet<String>, to_cancel: &HashSet<String>) -> bool {
    active.is_subset(to_cancel)
}

/// Whether a failure means this version should not be retried on its own (a download can fail
/// for the network alone).
const fn gives_up_on_version(failure: UpdateFailure) -> bool {
    matches!(failure, UpdateFailure::Signature | UpdateFailure::Install)
}

/// Where "Novedades" goes: the release of the available version, or the last one.
#[must_use]
pub fn release_url(status: &UpdateStatusDto) -> String {
    status.available.as_ref().map_or_else(
        || format!("{RELEASES}/latest"),
        |a| format!("{RELEASES}/tag/v{}", a.version),
    )
}

/// Which failure of the download it is.
fn download_failure(error: &UpdaterError) -> UpdateFailure {
    match error {
        UpdaterError::Minisign(_)
        | UpdaterError::Base64(_)
        | UpdaterError::SignatureUtf8(_)
        | UpdaterError::SignedVersionMismatch { .. }
        | UpdaterError::MissingSignedVersion => UpdateFailure::Signature,
        _ => UpdateFailure::Download,
    }
}

/// Reads (and removes) how to start after an update: `Some(true)` with the window. `None`: a
/// normal start.
#[must_use]
pub fn take_restart_mode(data_dir: &Path) -> Option<bool> {
    let file = data_dir.join(RESTART_FILE);
    let written = std::fs::metadata(&file).and_then(|m| m.modified()).ok()?;
    let mode = std::fs::read_to_string(&file).ok();
    if let Err(e) = std::fs::remove_file(&file) {
        tracing::warn!(error = %e, "restart mark not removed");
    }
    let age = SystemTime::now()
        .duration_since(written)
        .unwrap_or_default();
    if age > RESTART_VALID {
        return None;
    }
    match mode?.trim() {
        "window" => Some(true),
        "hidden" => Some(false),
        _ => None,
    }
}

/// Managed by Tauri: the state of the update.
pub struct Updates {
    state: Mutex<UpdateState>,
    /// What the last check found, to download it.
    found: Mutex<Option<Update>>,
    /// Stops the download or the wait in progress.
    cancel: Mutex<CancellationToken>,
    /// One change of the stored preferences at a time.
    prefs: tokio::sync::Mutex<()>,
    restart_file: PathBuf,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Updates {
    #[must_use]
    pub fn new(data_dir: &Path) -> Self {
        Self {
            state: Mutex::default(),
            found: Mutex::default(),
            cancel: Mutex::default(),
            prefs: tokio::sync::Mutex::default(),
            restart_file: data_dir.join(RESTART_FILE),
        }
    }
}

/// Who asked for the installation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    ByUser,
    /// "Instalar siempre automáticamente".
    Automatically,
}

/// Whether this build can replace itself.
fn support() -> InstallSupport {
    use tauri::utils::config::BundleType;
    if cfg!(debug_assertions) {
        return InstallSupport::Development;
    }
    match tauri::utils::platform::bundle_type() {
        Some(BundleType::Deb | BundleType::Rpm) => InstallSupport::AsksPassword,
        _ => InstallSupport::Yes,
    }
}

/// The current status.
pub fn status<R: Runtime>(app: &AppHandle<R>) -> UpdateStatusDto {
    lock(&app.state::<Updates>().state).dto(app.package_info().version.to_string(), support())
}

/// Changes the state and tells the windows (and the tray menu).
fn change<R: Runtime, T>(app: &AppHandle<R>, f: impl FnOnce(&mut UpdateState) -> T) -> T {
    let out = f(&mut lock(&app.state::<Updates>().state));
    emit(app);
    crate::tray::refresh(app);
    out
}

fn emit<R: Runtime>(app: &AppHandle<R>) {
    crate::app::emit_to_ui(app, UiEvent::UpdateStatus(status(app)));
}

/// Reads, changes and stores the preferences.
async fn change_prefs<R: Runtime>(
    app: &AppHandle<R>,
    backend: &Backend,
    f: impl FnOnce(&mut UpdatePreferences),
) -> Result<UpdatePreferences, RepoError> {
    let updates = app.state::<Updates>();
    let _one = updates.prefs.lock().await;
    let store = backend.background();
    let before = store.update_preferences().await?;
    let mut prefs = before.clone();
    f(&mut prefs);
    if prefs != before {
        store.set_update_preferences(&prefs).await?;
    }
    Ok(prefs)
}

/// Never again installs `version` on its own.
async fn skip<R: Runtime>(app: &AppHandle<R>, backend: &Backend, version: &str) {
    lock(&app.state::<Updates>().state).skipped = Some(version.to_owned());
    if let Err(e) = change_prefs(app, backend, |p| p.skipped = Some(version.to_owned())).await {
        tracing::warn!(error = %e, "update preferences not stored");
    }
}

/// "Instalar siempre automáticamente".
pub async fn set_automatic<R: Runtime>(
    app: &AppHandle<R>,
    backend: &Backend,
    enabled: bool,
) -> Result<(), RepoError> {
    change_prefs(app, backend, |p| p.automatic = enabled).await?;
    change(app, |s| s.automatic = enabled);
    tracing::info!(enabled, "automatic updates changed");
    Ok(())
}

/// Asks GitHub for a newer version (nothing if a check or an installation is in progress).
pub async fn check<R: Runtime>(app: &AppHandle<R>, backend: &Backend) {
    if !change(app, UpdateState::begin_check) {
        return;
    }
    let result = async {
        app.updater_builder()
            .timeout(CHECK_TIMEOUT)
            .configure_client(|c| c.read_timeout(READ_TIMEOUT))
            .build()?
            .check()
            .await
    }
    .await;
    let now = Timestamp::now();
    match result {
        Ok(found) => {
            let available = found.as_ref().map(|u| AvailableUpdateDto {
                version: u.version.clone(),
                published_at: u
                    .date
                    .and_then(|d| Timestamp::from_second(d.unix_timestamp()).ok())
                    .map(timestamp),
            });
            tracing::info!(available = ?available.as_ref().map(|a| &a.version), "updates checked");
            *lock(&app.state::<Updates>().found) = found;
            let version = available.as_ref().map(|a| a.version.clone());
            change(app, |s| s.checked(now, available));
            let mut announce = false;
            let saved = change_prefs(app, backend, |p| {
                p.last_checked_at = Some(now);
                if version.is_some() && p.notified != version && !p.automatic {
                    p.notified.clone_from(&version);
                    announce = true;
                }
            })
            .await;
            if let Err(e) = saved {
                tracing::warn!(error = %e, "update preferences not stored");
            }
            if let Some(version) = version.filter(|_| announce) {
                notify(
                    app,
                    &format!("Arka {version} disponible"),
                    "Ábrela para ver las novedades y actualizar.",
                );
            }
        }
        Err(e) => {
            tracing::warn!(error = %e, "updates not checked");
            change(app, |s| s.check_failed(now, e.to_string()));
        }
    }
}

fn notify<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    if let Err(e) = crate::app::show_system_notification(app, title, body) {
        tracing::debug!(error = %e, "update notification not shown");
    }
}

/// Stops the download or the wait for the copies.
pub fn cancel<R: Runtime>(app: &AppHandle<R>) {
    lock(&app.state::<Updates>().cancel).cancel();
}

/// Downloads, verifies, waits for the work in progress, installs and restarts.
pub async fn install<R: Runtime>(app: &AppHandle<R>, backend: &Arc<Backend>, asked: Asked) {
    if support() == InstallSupport::Development {
        return;
    }
    let updates = app.state::<Updates>();
    let Some(update) = lock(&updates.found).clone() else {
        return;
    };
    let stop = CancellationToken::new();
    {
        let mut state = lock(&updates.state);
        if !state.begin_install() {
            return;
        }
        *lock(&updates.cancel) = stop.clone();
    }
    change(app, |_| ());
    tracing::info!(version = %update.version, ?asked, "updating");

    // With copies in progress, the same question as "Salir de Arka".
    let mut wait = true;
    // The copies and restores the user chose to cancel: the only ones not waited for.
    let mut to_cancel = HashSet::new();
    if asked == Asked::ByUser {
        let (runs, restores) = backend.active_work().await;
        if let quit::QuitAction::Ask(question) = quit::on_quit(runs, restores) {
            match ask(app, &question).await {
                quit::QuitChoice::Wait => {}
                quit::QuitChoice::Cancel => {
                    wait = false;
                    to_cancel = backend.active_work_ids().await;
                }
                quit::QuitChoice::Back => {
                    change(app, UpdateState::stop);
                    return;
                }
            }
        }
    }

    let downloaded = tokio::select! {
        biased;
        () = stop.cancelled() => None,
        bytes = download(app, &update) => Some(bytes),
    };
    let bytes = match downloaded {
        None => {
            skip(app, backend, &update.version).await;
            change(app, UpdateState::stop);
            return;
        }
        Some(Err(e)) => {
            tracing::warn!(error = %e, "update not downloaded");
            let failure = download_failure(&e);
            if gives_up_on_version(failure) {
                skip(app, backend, &update.version).await;
            }
            change(app, |s| s.fail(failure, e.to_string()));
            return;
        }
        Some(Ok(bytes)) => bytes,
    };

    // No new scheduled copies from here on (they are misfires of the next start).
    change(app, |s| s.phase = UpdatePhase::Waiting);
    backend.scheduler().suspend();
    while wait && !idle(backend).await {
        tokio::select! {
            biased;
            () = stop.cancelled() => {}
            () = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
        if stop.is_cancelled() {
            break;
        }
    }
    if stop.is_cancelled() {
        skip(app, backend, &update.version).await;
        resume(backend);
        change(app, UpdateState::stop);
        return;
    }
    if !may_apply(asked, window_open(app), !backend.terminals().is_empty()) {
        // Arka is in use again: it tries another time, with nobody looking.
        resume(backend);
        change(app, UpdateState::stop);
        return;
    }
    change(app, |s| s.phase = UpdatePhase::Installing);
    apply(app, backend, update, bytes, &to_cancel).await;
}

async fn idle(backend: &Backend) -> bool {
    let (runs, restores) = backend.active_work().await;
    quit::done_waiting(runs, restores)
}

/// Waits for the copies and restores launched in the meantime.
async fn wait_for_new_work(backend: &Backend, to_cancel: &HashSet<String>) {
    while !backend.is_stopped() && !nothing_new(&backend.active_work_ids().await, to_cancel) {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

/// The scheduler goes on, unless Arka is waiting to quit.
fn resume(backend: &Backend) {
    if !crate::tray::waiting_to_quit() {
        backend.scheduler().unsuspend();
    }
}

async fn download<R: Runtime>(
    app: &AppHandle<R>,
    update: &Update,
) -> Result<Vec<u8>, UpdaterError> {
    let mut last = std::time::Instant::now();
    update
        .download(
            |chunk, total| {
                lock(&app.state::<Updates>().state).received(chunk as u64, total);
                if last.elapsed() >= PROGRESS_EVERY {
                    last = std::time::Instant::now();
                    emit(app);
                }
            },
            || {},
        )
        .await
}

/// Replaces the app and restarts it. On Windows the installer closes Arka, so the ordered
/// shutdown goes first; elsewhere the files are replaced with Arka running, and a failure
/// leaves it as it was. Installing can take minutes: a copy or restore launched meanwhile
/// ends before Arka closes.
async fn apply<R: Runtime>(
    app: &AppHandle<R>,
    backend: &Arc<Backend>,
    update: Update,
    bytes: Vec<u8>,
    to_cancel: &HashSet<String>,
) {
    let version = update.version.clone();
    let installing = version.clone();
    if let Err(e) = change_prefs(app, backend, |p| p.installing = Some(installing)).await {
        tracing::warn!(error = %e, "update preferences not stored");
    }
    if cfg!(windows) {
        wait_for_new_work(backend, to_cancel).await;
        mark_restart(app).await;
        if !crate::app::shutdown_for_update(app).await {
            // Arka is quitting: nothing was tried.
            return;
        }
    }
    let installed = tokio::task::spawn_blocking(move || update.install(bytes))
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()));
    if let Err(details) = installed {
        tracing::error!(error = %details, "update not installed");
        if !cfg!(windows) {
            let _ = change_prefs(app, backend, |p| p.installing = None).await;
            skip(app, backend, &version).await;
            resume(backend);
            change(app, |s| s.fail(UpdateFailure::Install, details));
            return;
        }
        // Windows: Arka is already stopped. It starts again and says it (`installing`).
    }
    if !cfg!(windows) {
        wait_for_new_work(backend, to_cancel).await;
        // Written now: it expires, and the window may have been opened or closed since.
        mark_restart(app).await;
        if !crate::app::shutdown_for_update(app).await {
            return;
        }
    }
    app.request_restart();
}

/// Writes how to start after the update ([`take_restart_mode`]).
async fn mark_restart<R: Runtime>(app: &AppHandle<R>) {
    let mode = if window_open(app) { "window" } else { "hidden" };
    let file = app.state::<Updates>().restart_file.clone();
    if let Err(e) = tokio::fs::write(&file, mode).await {
        tracing::warn!(error = %e, "restart mark not written");
    }
}

fn window_open<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.get_webview_window(crate::power::MAIN_WINDOW)
        .is_some_and(|w| w.is_visible().unwrap_or(false))
}

/// The question of "Salir de Arka", for the update.
async fn ask<R: Runtime>(app: &AppHandle<R>, question: &str) -> quit::QuitChoice {
    let (tx, rx) = tokio::sync::oneshot::channel();
    crate::tray::ask_about_work(app, "Actualizar Arka", question, move |choice| {
        let _ = tx.send(choice);
    });
    rx.await.unwrap_or(quit::QuitChoice::Back)
}

/// The text of the item of the tray menu.
pub fn menu_text<R: Runtime>(app: &AppHandle<R>) -> String {
    match lock(&app.state::<Updates>().state).available.as_ref() {
        Some(a) => format!("Actualizar a Arka {}…", a.version),
        None => "Buscar actualizaciones…".to_owned(),
    }
}

/// The item of the tray menu: Ajustes → Actualizaciones, checking if nothing is known.
pub fn open_from_menu<R: Runtime>(app: &AppHandle<R>) {
    crate::tray::open_main_window(app, Some(NotificationTargetDto::Updates));
    if lock(&app.state::<Updates>().state).available.is_some() {
        return;
    }
    if let Some(backend) = crate::app::backend_of(app) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { check(&app, &backend).await });
    }
}

/// Restores the preferences, tells how the last update went and keeps checking until the
/// backend stops.
pub fn spawn<R: Runtime>(app: &AppHandle<R>, backend: Arc<Backend>) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        started(&app, &backend).await;
        // A development build only checks when asked.
        if support() == InstallSupport::Development {
            return;
        }
        tokio::time::sleep(FIRST_CHECK).await;
        while !backend.is_stopped() {
            let attempt = lock(&app.state::<Updates>().state).last_attempt;
            if check_due(attempt, Timestamp::now()) {
                check(&app, &backend).await;
            }
            let working = !idle(&backend).await || !backend.terminals().is_empty();
            let state = lock(&app.state::<Updates>().state).clone();
            if may_install_alone(&state, support(), window_open(&app), working) {
                install(&app, &backend, Asked::Automatically).await;
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

/// The version that was being installed when Arka closed. If this is not it, the installation
/// failed and it is not retried on its own.
fn take_installing(prefs: &mut UpdatePreferences, current: &str) -> Option<String> {
    let installing = prefs.installing.take();
    if let Some(failed) = installing.as_ref().filter(|v| *v != current) {
        prefs.skipped = Some(failed.clone());
    }
    installing
}

/// The first thing after starting: the preferences and the result of an update.
async fn started<R: Runtime>(app: &AppHandle<R>, backend: &Backend) {
    let current = app.package_info().version.to_string();
    let mut installing = None;
    let prefs =
        match change_prefs(app, backend, |p| installing = take_installing(p, &current)).await {
            Ok(prefs) => prefs,
            Err(e) => {
                tracing::warn!(error = %e, "update preferences not read");
                return;
            }
        };
    let updated = installing.as_ref() == Some(&current);
    change(app, |s| {
        s.automatic = prefs.automatic;
        s.skipped = prefs.skipped;
        s.last_checked_at = prefs.last_checked_at;
        if let Some(version) = installing.filter(|_| !updated) {
            s.fail(
                UpdateFailure::Install,
                format!("Arka {version} was not installed"),
            );
        }
    });
    if updated {
        tracing::info!(version = %current, "Arka was updated");
        backend.app_updated(&current).await;
        notify(
            app,
            &format!("Arka se ha actualizado a la versión {current}"),
            "Las copias programadas siguen como estaban.",
        );
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn at(h: i8, m: i8) -> Timestamp {
        arka_time::utc_at(2026, 12, 31, h, m, 0).unwrap()
    }

    fn version(v: &str) -> AvailableUpdateDto {
        AvailableUpdateDto {
            version: v.into(),
            published_at: None,
        }
    }

    fn available() -> UpdateState {
        let mut s = UpdateState::default();
        assert!(s.begin_check());
        s.checked(at(10, 0), Some(version("0.7.0")));
        s
    }

    #[test]
    fn checks_at_the_start_daily_and_hourly_after_a_failure() {
        assert!(check_due(None, at(10, 0)));
        assert!(!check_due(Some((at(10, 0), true)), at(23, 0)));
        assert!(check_due(
            Some((at(10, 0) - SignedDuration::from_hours(24), true)),
            at(10, 0)
        ));
        assert!(!check_due(Some((at(10, 0), false)), at(10, 59)));
        assert!(check_due(Some((at(10, 0), false)), at(11, 0)));
        assert!(check_due(Some((at(10, 0), true)), at(9, 0)), "clock back");
    }

    #[test]
    fn a_failed_check_keeps_what_was_known() {
        let mut s = available();
        assert!(s.begin_check());
        assert!(!s.begin_check(), "one at a time");
        s.check_failed(at(11, 0), "offline".into());
        assert_eq!(s.phase, UpdatePhase::Available);
        assert_eq!(s.available, Some(version("0.7.0")));
        assert_eq!(s.last_checked_at, Some(at(10, 0)));
        assert_eq!(s.error.as_ref().unwrap().kind, UpdateFailure::Check);
        s.begin_check();
        s.checked(at(12, 0), None);
        assert_eq!((s.phase, s.error), (UpdatePhase::UpToDate, None));
    }

    #[test]
    fn installs_only_what_is_available_and_once() {
        let mut s = UpdateState::default();
        assert!(!s.begin_install(), "nothing to install");
        let mut s2 = available();
        assert!(s2.begin_install());
        assert!(!s2.begin_install());
        assert!(!s2.begin_check(), "not while installing");
        s2.received(10, Some(100));
        s2.received(5, Some(100));
        assert_eq!((s2.downloaded, s2.total), (15, Some(100)));
        s2.stop();
        assert_eq!(s2.phase, UpdatePhase::Available);
        assert!(s2.begin_install());
        assert_eq!(s2.downloaded, 0, "starts again");
        s.fail(UpdateFailure::Install, "x".into());
        assert_eq!(s.phase, UpdatePhase::Idle);
    }

    #[test]
    fn alone_only_when_nobody_notices() {
        let mut s = available();
        let ok = InstallSupport::Yes;
        assert!(!may_install_alone(&s, ok, false, false), "not asked for");
        s.automatic = true;
        assert!(may_install_alone(&s, ok, false, false));
        assert!(!may_install_alone(&s, ok, true, false), "window open");
        assert!(!may_install_alone(&s, ok, false, true), "copying");
        assert!(!may_install_alone(
            &s,
            InstallSupport::AsksPassword,
            false,
            false
        ));
        s.fail(UpdateFailure::Download, "offline".into());
        assert!(!may_install_alone(&s, ok, false, false), "after a failure");
    }

    #[test]
    fn a_failed_or_cancelled_version_is_left_to_the_user() {
        let ok = InstallSupport::Yes;
        let mut s = available();
        s.automatic = true;
        s.skipped = Some("0.7.0".into());
        // Also after a later check, which clears the error.
        assert!(s.begin_check());
        s.checked(at(12, 0), Some(version("0.7.0")));
        assert!(!may_install_alone(&s, ok, false, false));
        assert!(s.begin_install(), "by hand it can be");
        s.stop();
        s.checked(at(13, 0), Some(version("0.7.1")));
        assert!(may_install_alone(&s, ok, false, false), "a newer one");
    }

    #[test]
    fn an_installation_that_did_not_happen_is_skipped_at_the_next_start() {
        let mut prefs = UpdatePreferences {
            installing: Some("0.7.0".into()),
            ..UpdatePreferences::default()
        };
        assert_eq!(
            take_installing(&mut prefs, "0.6.0"),
            Some("0.7.0".to_owned())
        );
        assert_eq!(prefs.installing, None);
        assert_eq!(prefs.skipped, Some("0.7.0".into()));

        let mut prefs = UpdatePreferences {
            installing: Some("0.7.0".into()),
            ..UpdatePreferences::default()
        };
        take_installing(&mut prefs, "0.7.0");
        assert_eq!(prefs.skipped, None, "installed");

        assert!(gives_up_on_version(UpdateFailure::Install));
        assert!(gives_up_on_version(UpdateFailure::Signature));
        assert!(!gives_up_on_version(UpdateFailure::Download));
    }

    #[test]
    fn an_automatic_update_is_not_applied_once_arka_is_in_use() {
        assert!(may_apply(Asked::Automatically, false, false));
        assert!(!may_apply(Asked::Automatically, true, false), "window");
        assert!(!may_apply(Asked::Automatically, false, true), "terminal");
        assert!(may_apply(Asked::ByUser, true, true));
    }

    #[test]
    fn work_launched_while_installing_is_waited_for() {
        let ids = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect::<HashSet<_>>();
        assert!(nothing_new(&ids(&[]), &ids(&[])));
        assert!(!nothing_new(&ids(&["new"]), &ids(&[])));
        assert!(nothing_new(&ids(&["old"]), &ids(&["old"])), "to cancel");
        assert!(!nothing_new(&ids(&["old", "new"]), &ids(&["old"])));
    }

    #[test]
    fn the_release_page_of_the_version() {
        let dto = |s: &UpdateState| s.dto("0.6.0".into(), InstallSupport::Yes);
        assert_eq!(
            release_url(&dto(&available())),
            "https://github.com/josAlba/Arka/releases/tag/v0.7.0"
        );
        assert!(release_url(&dto(&UpdateState::default())).ends_with("/latest"));
    }

    #[test]
    fn the_restart_mark_is_read_once() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(take_restart_mode(dir.path()), None);
        let file = dir.path().join(RESTART_FILE);
        std::fs::write(&file, "hidden").unwrap();
        assert_eq!(take_restart_mode(dir.path()), Some(false));
        assert_eq!(take_restart_mode(dir.path()), None, "removed");
        std::fs::write(&file, "window").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        assert_eq!(take_restart_mode(dir.path()), None, "too old");
    }

    #[test]
    fn a_bad_signature_is_not_a_download_problem() {
        let mismatch = UpdaterError::SignedVersionMismatch {
            signed: "0.5.0".into(),
            announced: "0.9.0".into(),
        };
        assert_eq!(download_failure(&mismatch), UpdateFailure::Signature);
        assert_eq!(
            download_failure(&UpdaterError::Network("404".into())),
            UpdateFailure::Download
        );
    }

    /// The configuration the plugin reads: HTTPS, a key and signed versions.
    #[test]
    fn the_configuration_of_the_plugin() {
        let json: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let config: tauri_plugin_updater::Config =
            serde_json::from_value(json["plugins"]["updater"].clone()).unwrap();
        assert!(config.require_signed_version);
        assert!(!config.allow_downgrades);
        assert!(!config.pubkey.is_empty());
        assert_eq!(config.endpoints.len(), 1);
        assert_eq!(config.endpoints[0].scheme(), "https");
    }
}
