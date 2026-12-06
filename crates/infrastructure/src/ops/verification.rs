//! The periodic verification of the stored versions (RF-22): a background service that, when
//! a pass is due (every `every_days`, inside the quiet hours of this computer) or when the
//! user asks ("Verificar todo ahora"), dispatches `VerifyVersion` for every stored version,
//! the least recently verified first, one at a time (low priority), pausing while a backup
//! runs (the repository is the destination of every run) and leaving a summary in the
//! activity log. A scheduled pass that leaves the quiet hours stops and goes on in the next
//! window; a pass asked by the user runs to the end.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use arka_application::AppError;
use arka_application::bus::CommandBus;
use arka_application::dto::{ActivityCategory, ActivityLevel, VersionStatusDto};
use arka_application::ops::commands::VerifyVersion;
use arka_application::ops::dto::VersionIntegrityDto;
use arka_application::ops::ports::{
    ActivityRecorder, VerificationProgress, VerificationRunner, VerificationSchedule,
    VersionCatalog,
};
use arka_application::ports::{Clock, RepoError, RunRepository, SettingsRepository};
use arka_application::storage::commands::{CheckRepositories, RepositoriesCheckDto};
use arka_domain::catalog::BackupVersion;
use arka_domain::shared::VersionId;
use arka_time::CivilDateTime;
use arka_time::{SignedDuration, TimeZone, Timestamp};
use async_trait::async_trait;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::persistence::SqliteSettingsRepository;

/// Dispatches one `VerifyVersion` (the command bus of the app).
#[async_trait]
pub trait VerifyDispatcher: Send + Sync {
    async fn verify(&self, version: VersionId) -> Result<VersionIntegrityDto, AppError>;

    /// Checks the packs of the deduplicated repositories (`CheckRepositories`, ADR-013 §7):
    /// before the versions, so the copies whose chunks are lost are already corrupt.
    async fn check_repositories(&self) -> Result<RepositoriesCheckDto, AppError> {
        Ok(RepositoriesCheckDto::default())
    }
}

#[async_trait]
impl VerifyDispatcher for CommandBus {
    async fn verify(&self, version: VersionId) -> Result<VersionIntegrityDto, AppError> {
        self.dispatch(VerifyVersion {
            version_id: version.to_string(),
        })
        .await
    }

    async fn check_repositories(&self) -> Result<RepositoriesCheckDto, AppError> {
        self.dispatch(CheckRepositories::default()).await
    }
}

/// Where the end of the last complete pass is kept.
#[async_trait]
pub trait VerificationLog: Send + Sync {
    async fn last_pass(&self) -> Result<Option<Timestamp>, RepoError>;
    async fn record_pass(&self, at: Timestamp) -> Result<(), RepoError>;
}

#[async_trait]
impl VerificationLog for SqliteSettingsRepository {
    async fn last_pass(&self) -> Result<Option<Timestamp>, RepoError> {
        self.verification_last_pass().await
    }

    async fn record_pass(&self, at: Timestamp) -> Result<(), RepoError> {
        self.record_verification_pass(at).await
    }
}

/// In memory (tests).
#[derive(Debug, Default)]
pub struct MemoryVerificationLog(Mutex<Option<Timestamp>>);

#[async_trait]
impl VerificationLog for MemoryVerificationLog {
    async fn last_pass(&self) -> Result<Option<Timestamp>, RepoError> {
        Ok(*lock(&self.0))
    }

    async fn record_pass(&self, at: Timestamp) -> Result<(), RepoError> {
        *lock(&self.0) = Some(at);
        Ok(())
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The local time of an instant (the quiet hours are in the time zone of this computer).
pub type LocalTime = Arc<dyn Fn(Timestamp) -> CivilDateTime + Send + Sync>;

/// What the service needs.
#[derive(Clone)]
pub struct VerificationDeps {
    pub catalog: Arc<dyn VersionCatalog>,
    pub runs: Arc<dyn RunRepository>,
    pub settings: Arc<dyn SettingsRepository>,
    pub log: Arc<dyn VerificationLog>,
    pub activity: Arc<dyn ActivityRecorder>,
    pub dispatcher: Arc<dyn VerifyDispatcher>,
    pub clock: Arc<dyn Clock>,
}

/// Timing of the service (shorter in tests).
#[derive(Debug, Clone, Copy)]
pub struct VerificationTiming {
    /// How often it checks whether a pass is due.
    pub tick: Duration,
    /// Pause between two versions (low priority).
    pub pause: Duration,
    /// How often it looks again while backups are running.
    pub busy_poll: Duration,
}

impl Default for VerificationTiming {
    fn default() -> Self {
        Self {
            tick: Duration::from_secs(60),
            pause: Duration::from_millis(250),
            busy_poll: Duration::from_secs(15),
        }
    }
}

#[derive(Debug, Default)]
struct State {
    running: bool,
    /// "Verificar todo ahora" was asked.
    requested: bool,
    checked: u32,
    total: u32,
    last_pass: Option<Timestamp>,
    /// The last schedule read from the settings (to show the next pass).
    schedule: Option<VerificationSchedule>,
}

/// See the module docs.
pub struct VerificationService {
    deps: VerificationDeps,
    timing: VerificationTiming,
    local: LocalTime,
    state: Mutex<State>,
    wake: Notify,
    /// Called after every version and at the end of a pass (the UI refetches).
    on_progress: Option<Arc<dyn Fn() + Send + Sync>>,
}

/// What a pass found.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PassSummary {
    pub checked: u32,
    pub corrupt: u32,
    pub missing: u32,
    /// Packs of deduplicated repositories read back.
    pub packs_checked: u64,
    /// Packs found damaged or absent.
    pub damaged_packs: u32,
    /// The pass ended (it was not interrupted by the window, the cancellation or an
    /// unavailable repository).
    pub complete: bool,
}

impl VerificationService {
    #[must_use]
    pub fn new(deps: VerificationDeps) -> Self {
        Self {
            deps,
            timing: VerificationTiming::default(),
            local: Arc::new(|t: Timestamp| t.to_zoned_datetime(TimeZone::system()).datetime()),
            state: Mutex::new(State::default()),
            wake: Notify::new(),
            on_progress: None,
        }
    }

    #[must_use]
    pub fn with_timing(mut self, timing: VerificationTiming) -> Self {
        self.timing = timing;
        self
    }

    /// The local time of this computer (tests fix it).
    #[must_use]
    pub fn with_local_time(mut self, local: LocalTime) -> Self {
        self.local = local;
        self
    }

    #[must_use]
    pub fn with_progress_observer(mut self, observer: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_progress = Some(observer);
        self
    }

    fn notify_progress(&self) {
        if let Some(observer) = &self.on_progress {
            observer();
        }
    }

    /// The first instant at or after `from` inside the quiet hours.
    fn next_window(&self, schedule: &VerificationSchedule, from: Timestamp) -> Timestamp {
        let mut at = from;
        for _ in 0..48 {
            if schedule.in_window(&(self.local)(at)) {
                return at;
            }
            at += SignedDuration::from_hours(1);
            // Round to the hour so the window is entered at its start.
            at = at.with_minute_second(0, 0).unwrap_or(at);
        }
        from
    }

    /// Loads the last pass (call once before [`Self::spawn`]).
    pub async fn load(&self) {
        match self.deps.log.last_pass().await {
            Ok(last) => lock(&self.state).last_pass = last,
            Err(e) => tracing::warn!(error = %e, "last verification pass unknown"),
        }
        if let Ok(settings) = self.deps.settings.get().await {
            self.set_schedule(settings.verification);
        }
    }

    /// The schedule changed (after `UpdateSettings`).
    pub fn set_schedule(&self, schedule: VerificationSchedule) {
        lock(&self.state).schedule = Some(schedule);
    }

    /// Runs until `cancel`.
    pub fn spawn(self: Arc<Self>, cancel: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(async move {
            self.load().await;
            let mut ticker = tokio::time::interval(self.timing.tick);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    () = self.wake.notified() => {}
                    _ = ticker.tick() => {}
                }
                let manual = std::mem::take(&mut lock(&self.state).requested);
                if !manual && !self.is_due().await {
                    continue;
                }
                let summary = self.run_pass(manual, &cancel).await;
                tracing::info!(?summary, manual, "verification pass finished");
            }
            lock(&self.state).running = false;
        })
    }

    async fn is_due(&self) -> bool {
        let Ok(settings) = self.deps.settings.get().await else {
            return false;
        };
        let schedule = settings.verification;
        self.set_schedule(schedule);
        let now = self.deps.clock.now();
        let last = lock(&self.state).last_pass;
        schedule.is_due(last, now) && schedule.in_window(&(self.local)(now))
    }

    async fn wait_for_idle_repository(&self, cancel: &CancellationToken) -> bool {
        loop {
            match self.deps.runs.list_active().await {
                Ok(active) if active.is_empty() => return true,
                Ok(_) => {}
                Err(e) => tracing::warn!(error = %e, "active runs unknown"),
            }
            tokio::select! {
                () = cancel.cancelled() => return false,
                () = tokio::time::sleep(self.timing.busy_poll) => {}
            }
        }
    }

    /// One pass over every stored version (see the module docs).
    pub async fn run_pass(&self, manual: bool, cancel: &CancellationToken) -> PassSummary {
        let mut versions: Vec<BackupVersion> = match self.deps.catalog.all().await {
            Ok(all) => all
                .into_iter()
                .filter(|v| !v.status().is_deleted())
                .collect(),
            Err(e) => {
                tracing::warn!(error = %e, "versions unavailable for the verification");
                return PassSummary::default();
            }
        };
        // The least recently verified first.
        versions.sort_by_key(BackupVersion::last_verified_at);
        {
            let mut state = lock(&self.state);
            state.running = true;
            state.checked = 0;
            state.total = u32::try_from(versions.len()).unwrap_or(u32::MAX);
        }
        self.notify_progress();
        let mut summary = PassSummary::default();
        let mut interrupted = false;
        // The packs of the deduplicated repositories first (a rotating sample of each).
        if self.wait_for_idle_repository(cancel).await {
            match self.deps.dispatcher.check_repositories().await {
                Ok(check) => {
                    summary.damaged_packs = check.damaged_packs;
                    summary.packs_checked = check.packs_checked;
                }
                Err(e) => tracing::warn!(error = %e, "repositories not checked"),
            }
        } else {
            interrupted = true;
        }
        for version in versions {
            if interrupted {
                break;
            }
            // Never at the same time as a backup to the same destination.
            if !self.wait_for_idle_repository(cancel).await {
                interrupted = true;
                break;
            }
            if !manual {
                let Ok(settings) = self.deps.settings.get().await else {
                    interrupted = true;
                    break;
                };
                let now = (self.local)(self.deps.clock.now());
                if !settings.verification.enabled || !settings.verification.in_window(&now) {
                    interrupted = true;
                    break;
                }
            }
            match self.deps.dispatcher.verify(version.id()).await {
                Ok(result) => match result.status {
                    VersionStatusDto::Corrupt => summary.corrupt += 1,
                    VersionStatusDto::Missing => summary.missing += 1,
                    _ => {}
                },
                Err(AppError::Unavailable(reason)) => {
                    tracing::warn!(reason, "repository unavailable: verification stopped");
                    interrupted = true;
                    break;
                }
                Err(e) => {
                    tracing::warn!(version_id = %version.id(), error = %e, "version not verified")
                }
            }
            summary.checked += 1;
            lock(&self.state).checked = summary.checked;
            self.notify_progress();
            tokio::select! {
                () = cancel.cancelled() => {
                    interrupted = true;
                    break;
                }
                () = tokio::time::sleep(self.timing.pause) => {}
            }
        }
        summary.complete = !interrupted;
        let now = self.deps.clock.now();
        if summary.complete {
            if let Err(e) = self.deps.log.record_pass(now).await {
                tracing::warn!(error = %e, "verification pass not recorded");
            }
            lock(&self.state).last_pass = Some(now);
        }
        if summary.checked > 0 || summary.packs_checked > 0 {
            let problems = summary.corrupt + summary.missing;
            let mut message = format!(
                "Verificación {}: {} versiones comprobadas, {} correctas, {} corruptas y {} desaparecidas",
                if summary.complete {
                    "completada"
                } else {
                    "interrumpida"
                },
                summary.checked,
                summary.checked - problems,
                summary.corrupt,
                summary.missing,
            );
            if summary.packs_checked > 0 {
                message.push_str(&format!(
                    "; {} paquetes de copias incrementales leídos, {} dañados",
                    summary.packs_checked, summary.damaged_packs
                ));
            }
            let level = if problems > 0 || summary.damaged_packs > 0 {
                ActivityLevel::Warn
            } else {
                ActivityLevel::Info
            };
            if let Err(e) = self
                .deps
                .activity
                .record(
                    now,
                    ActivityCategory::System,
                    level,
                    "verification.pass",
                    message,
                )
                .await
            {
                tracing::warn!(error = %e, "verification summary not recorded");
            }
        }
        lock(&self.state).running = false;
        self.notify_progress();
        summary
    }
}

/// `DateTime` at the start of its hour.
trait StartOfHour: Sized {
    fn with_minute_second(self, minute: u32, second: u32) -> Option<Self>;
}

impl StartOfHour for Timestamp {
    fn with_minute_second(self, minute: u32, second: u32) -> Option<Self> {
        let local = self.to_zoned_datetime(TimeZone::UTC).datetime();
        local
            .with()
            .minute(i8::try_from(minute).ok()?)
            .second(i8::try_from(second).ok()?)
            .subsec_nanosecond(0)
            .build()
            .ok()?
            .to_zoned_datetime(TimeZone::UTC)
            .ok()
            .map(|z| z.timestamp())
    }
}

impl VerificationRunner for VerificationService {
    fn start(&self) -> bool {
        let mut state = lock(&self.state);
        if state.running || state.requested {
            return false;
        }
        state.requested = true;
        drop(state);
        self.wake.notify_one();
        true
    }

    fn progress(&self) -> VerificationProgress {
        let (running, checked, total, last, schedule) = {
            let s = lock(&self.state);
            (
                s.running || s.requested,
                s.checked,
                s.total,
                s.last_pass,
                s.schedule,
            )
        };
        VerificationProgress {
            running,
            checked,
            total,
            last_pass_at: last,
            next_pass_at: schedule.and_then(|s| self.next_pass(&s)),
        }
    }
}

impl VerificationService {
    /// When the next scheduled pass starts (`None` if disabled).
    #[must_use]
    pub fn next_pass(&self, schedule: &VerificationSchedule) -> Option<Timestamp> {
        if !schedule.enabled {
            return None;
        }
        let now = self.deps.clock.now();
        let due = lock(&self.state).last_pass.map_or(now, |last| {
            (last + SignedDuration::from_hours(24 * (i64::from(schedule.every_days.max(1)))))
                .max(now)
        });
        Some(self.next_window(schedule, due))
    }
}
