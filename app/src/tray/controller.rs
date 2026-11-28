//! The controller of the tray ([`drive`]): asks `GetTrayStatus` whenever a relevant UI event
//! arrives (coalesced), turns it into a [`TrayView`] and animates the wave while copying. It
//! survives transient errors of the query (logs and retries) and only ends when the backend
//! has stopped.
//!
//! Reduced motion: with the system setting (macOS) or Arka's own "Movimiento reducido" on, the
//! wave runs one loop and stays still.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::AppError;
use arka_application::background::dto::TrayStatusDto;
use arka_application::dto::RunProgressDto;
use tokio::sync::Notify;

use super::icon::{FRAME_TIME, FRAMES, Glyph};
use super::state::{IconState, TrayView, view};
use crate::events::{UiEmitter, UiEvent};

/// Wait before asking again after an error.
pub const RETRY_AFTER: Duration = Duration::from_secs(5);
/// Bursts of events are coalesced.
pub const COALESCE: Duration = Duration::from_millis(250);
/// While copying, the texts (percentage) follow the progress this often.
pub const TEXT_EVERY: Duration = Duration::from_secs(1);

/// Listens to the UI events to know when the tray must refresh.
#[derive(Debug, Default)]
pub struct TrayEmitter {
    dirty: Notify,
    active: AtomicUsize,
    restoring: AtomicUsize,
    progress: Mutex<Vec<RunProgressDto>>,
    /// Arka's own "Movimiento reducido" (sent by the UI).
    app_reduced: AtomicBool,
}

impl TrayEmitter {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Runs in the last progress sample.
    #[must_use]
    pub fn active_runs(&self) -> usize {
        self.active.load(Ordering::SeqCst)
    }

    /// The last `run://progress` sample.
    #[must_use]
    pub fn progress(&self) -> Vec<RunProgressDto> {
        self.progress
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Asks the controller to refresh (settings, login item, pause).
    pub fn refresh(&self) {
        self.dirty.notify_one();
    }

    /// Arka's own "Movimiento reducido".
    pub fn set_app_reduced_motion(&self, reduced: bool) {
        if self.app_reduced.swap(reduced, Ordering::SeqCst) != reduced {
            self.dirty.notify_one();
        }
    }

    #[must_use]
    pub fn app_reduced_motion(&self) -> bool {
        self.app_reduced.load(Ordering::SeqCst)
    }
}

impl UiEmitter for TrayEmitter {
    fn emit(&self, event: UiEvent) {
        match event {
            UiEvent::RunProgress(sample) => {
                let n = sample.len();
                *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = sample;
                if self.active.swap(n, Ordering::SeqCst) != n {
                    self.dirty.notify_one();
                }
            }
            UiEvent::RestoreProgress(sample) => {
                let n = sample.len();
                if self.restoring.swap(n, Ordering::SeqCst) != n {
                    self.dirty.notify_one();
                }
            }
            UiEvent::RunState(_)
            | UiEvent::RestoreState(_)
            | UiEvent::ReadModelInvalidated(_)
            | UiEvent::RepositoryStatus(_)
            | UiEvent::AppNotification(_) => self.dirty.notify_one(),
            UiEvent::ServerHealth(_)
            | UiEvent::ExplorerProgress(_)
            | UiEvent::ContainerMetrics(_)
            | UiEvent::ContainerConnection(_)
            | UiEvent::AppNavigate(_)
            | UiEvent::FileTransfers(_)
            | UiEvent::DeliveryProgress(_)
            | UiEvent::TransferProgress(_) => {}
        }
    }
}

/// Where the controller gets the status (the backend; a fake in the tests).
pub trait StatusSource: Send + Sync + 'static {
    fn tray_status(
        &self,
    ) -> impl std::future::Future<Output = Result<TrayStatusDto, AppError>> + Send;
    /// The backend has stopped for good: the controller ends.
    fn is_stopped(&self) -> bool;
}

/// What the controller changes on screen (the tray; a recorder in the tests).
pub trait TraySurface: Send + 'static {
    /// Texts and menu (tooltip, status line, "Notificaciones (n)", pause, login item).
    fn update(&self, view: &TrayView);
    /// The image.
    fn show(&self, glyph: Glyph);
    /// The system asks for reduced motion (read on every refresh: it is cheap).
    fn system_reduced_motion(&self) -> bool {
        false
    }
}

const fn still(state: IconState) -> Glyph {
    match state {
        IconState::Copying => Glyph::Copying(0),
        IconState::Critical => Glyph::Critical,
        IconState::Warning => Glyph::Warning,
        IconState::Paused => Glyph::Paused,
        IconState::Idle => Glyph::Idle,
    }
}

/// The controller loop (see the module docs).
pub async fn drive<S: StatusSource, V: TraySurface>(
    source: S,
    surface: V,
    events: Arc<TrayEmitter>,
) {
    let mut last_view: Option<TrayView> = None;
    let mut last_glyph: Option<Glyph> = None;
    let mut status: Option<TrayStatusDto> = None;
    let mut frame = 0usize;
    let mut loops = 0usize;
    let mut reduced = false;
    let mut failures = 0u32;
    let mut retry = false;
    let mut text_due = tokio::time::Instant::now() + TEXT_EVERY;
    events.dirty.notify_one();
    loop {
        let copying = last_view
            .as_ref()
            .is_some_and(|v| v.icon == IconState::Copying);
        let animating = copying && !(reduced && loops >= 1);
        tokio::select! {
            () = events.dirty.notified() => {
                tokio::time::sleep(COALESCE).await;
                match source.tray_status().await {
                    Ok(s) => {
                        failures = 0;
                        retry = false;
                        status = Some(s);
                    }
                    Err(e) => {
                        if source.is_stopped() {
                            break;
                        }
                        failures = failures.saturating_add(1);
                        if failures.is_power_of_two() {
                            tracing::warn!(error = %e, failures, "tray status failed; retrying");
                        }
                        retry = true;
                        continue;
                    }
                }
                reduced = events.app_reduced_motion() || surface.system_reduced_motion();
            }
            () = tokio::time::sleep(FRAME_TIME), if animating => {
                frame = (frame + 1) % FRAMES;
                if frame == 0 {
                    loops += 1;
                }
                let glyph = Glyph::Copying(frame);
                surface.show(glyph);
                last_glyph = Some(glyph);
                continue;
            }
            () = tokio::time::sleep_until(text_due), if copying => {
                text_due = tokio::time::Instant::now() + TEXT_EVERY;
            }
            () = tokio::time::sleep(RETRY_AFTER), if retry => {
                retry = false;
                events.dirty.notify_one();
                continue;
            }
        }
        let Some(current) = &status else {
            continue;
        };
        let next = view(current, &events.progress(), &chrono::Local::now());
        if last_view.as_ref() != Some(&next) {
            surface.update(&next);
        }
        if next.icon == IconState::Copying {
            if !copying {
                frame = 0;
                loops = 0;
                text_due = tokio::time::Instant::now() + TEXT_EVERY;
            }
        } else {
            let glyph = still(next.icon);
            if last_glyph != Some(glyph) {
                surface.show(glyph);
                last_glyph = Some(glyph);
            }
        }
        if next.icon == IconState::Copying
            && last_glyph.is_none_or(|g| !matches!(g, Glyph::Copying(_)))
        {
            surface.show(Glyph::Copying(frame));
            last_glyph = Some(Glyph::Copying(frame));
        }
        last_view = Some(next);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::super::state::tests::{run, status};
    use super::*;
    use arka_application::background::dto::SchedulePauseDto;

    /// A source with a status to answer, and failures first.
    #[derive(Default)]
    struct Fake {
        status: Mutex<Option<TrayStatusDto>>,
        failures: AtomicUsize,
        stopped: AtomicBool,
    }

    impl Fake {
        fn set(&self, s: TrayStatusDto) {
            *self.status.lock().unwrap() = Some(s);
        }
    }

    impl StatusSource for Arc<Fake> {
        async fn tray_status(&self) -> Result<TrayStatusDto, AppError> {
            let left = self.failures.load(Ordering::SeqCst);
            if left > 0 {
                self.failures.store(left - 1, Ordering::SeqCst);
                return Err(AppError::Internal("database is locked".into()));
            }
            Ok(self.status.lock().unwrap().clone().unwrap_or_else(status))
        }

        fn is_stopped(&self) -> bool {
            self.stopped.load(Ordering::SeqCst)
        }
    }

    #[derive(Clone, Default)]
    struct Recorder {
        views: Arc<Mutex<Vec<TrayView>>>,
        glyphs: Arc<Mutex<Vec<Glyph>>>,
        system_reduced: Arc<AtomicBool>,
    }

    impl Recorder {
        fn last_glyph(&self) -> Option<Glyph> {
            self.glyphs.lock().unwrap().last().copied()
        }

        fn last_view(&self) -> TrayView {
            self.views.lock().unwrap().last().cloned().unwrap()
        }

        fn frames(&self) -> usize {
            self.glyphs
                .lock()
                .unwrap()
                .iter()
                .filter(|g| matches!(g, Glyph::Copying(_)))
                .count()
        }
    }

    impl TraySurface for Recorder {
        fn update(&self, view: &TrayView) {
            self.views.lock().unwrap().push(view.clone());
        }

        fn show(&self, glyph: Glyph) {
            self.glyphs.lock().unwrap().push(glyph);
        }

        fn system_reduced_motion(&self) -> bool {
            self.system_reduced.load(Ordering::SeqCst)
        }
    }

    fn start(fake: &Arc<Fake>, rec: &Recorder) -> (Arc<TrayEmitter>, tokio::task::JoinHandle<()>) {
        let events = Arc::new(TrayEmitter::new());
        let task = tokio::spawn(drive(fake.clone(), rec.clone(), events.clone()));
        (events, task)
    }

    /// Every state on screen, one after the other, with its priority.
    #[tokio::test(start_paused = true)]
    async fn the_icon_follows_every_state() {
        let fake = Arc::new(Fake::default());
        let rec = Recorder::default();
        let (events, _task) = start(&fake, &rec);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(rec.last_glyph(), Some(Glyph::Idle));
        assert_eq!(rec.last_view().tooltip, "Arka · todo al día");

        let mut s = status();
        s.pause = Some(SchedulePauseDto {
            since: "2026-11-27T10:00:00Z".into(),
            until: None,
        });
        let steps = [
            ("paused", Glyph::Paused),
            ("warning", Glyph::Warning),
            ("critical", Glyph::Critical),
        ];
        for (step, glyph) in steps {
            match step {
                "warning" => {
                    s.alerts.open = 1;
                    s.alerts.open_warning = 1;
                }
                "critical" => {
                    s.alerts.open = 2;
                    s.alerts.open_critical = 1;
                }
                _ => {}
            }
            fake.set(s.clone());
            events.refresh();
            tokio::time::sleep(Duration::from_secs(1)).await;
            assert_eq!(rec.last_glyph(), Some(glyph), "{step}");
        }
        // Copying beats everything and animates.
        s.runs.push(run("shop"));
        fake.set(s.clone());
        events.refresh();
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert!(rec.frames() > FRAMES, "the wave loops");
        assert_eq!(rec.last_view().icon, IconState::Copying);
        // Back to critical when the copy ends: the wave stops.
        s.runs.clear();
        fake.set(s.clone());
        events.refresh();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(rec.last_glyph(), Some(Glyph::Critical));
        let frames = rec.frames();
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(rec.frames(), frames, "still");
    }

    #[tokio::test(start_paused = true)]
    async fn reduced_motion_stops_after_one_loop() {
        let fake = Arc::new(Fake::default());
        let mut s = status();
        s.runs.push(run("shop"));
        fake.set(s);
        let rec = Recorder::default();
        let (events, _task) = start(&fake, &rec);
        events.set_app_reduced_motion(true);
        tokio::time::sleep(Duration::from_secs(5)).await;
        let frames = rec.frames();
        assert!(
            (FRAMES..=FRAMES + 2).contains(&frames),
            "one loop, then still: {frames}"
        );
        assert_eq!(rec.last_glyph(), Some(Glyph::Copying(0)));
        // The system setting does the same (macOS).
        let fake = Arc::new(Fake::default());
        let mut s = status();
        s.runs.push(run("shop"));
        fake.set(s);
        let rec = Recorder::default();
        rec.system_reduced.store(true, Ordering::SeqCst);
        let (_events, _task) = start(&fake, &rec);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert!(rec.frames() <= FRAMES + 2);
    }

    #[tokio::test(start_paused = true)]
    async fn the_percentage_follows_the_progress() {
        use super::super::state::tests::sample;
        let fake = Arc::new(Fake::default());
        let mut s = status();
        s.runs.push(run("shop"));
        fake.set(s);
        let rec = Recorder::default();
        let (events, _task) = start(&fake, &rec);
        events.emit(UiEvent::RunProgress(vec![sample("run-shop", 10, 100)]));
        tokio::time::sleep(Duration::from_secs(2)).await;
        assert_eq!(rec.last_view().tooltip, "Arka · copiando shop (10 %)");
        events.emit(UiEvent::RunProgress(vec![sample("run-shop", 62, 100)]));
        tokio::time::sleep(Duration::from_millis(1_500)).await;
        assert_eq!(rec.last_view().tooltip, "Arka · copiando shop (62 %)");
    }

    /// A transient error of the query used to end the loop for good.
    #[tokio::test(start_paused = true)]
    async fn a_failed_status_is_retried() {
        let fake = Arc::new(Fake::default());
        fake.failures.store(2, Ordering::SeqCst);
        let rec = Recorder::default();
        let (events, task) = start(&fake, &rec);
        tokio::time::sleep(RETRY_AFTER * 4).await;
        assert_eq!(rec.views.lock().unwrap().len(), 1);
        assert_eq!(rec.last_view().tooltip, "Arka · todo al día");
        assert!(!task.is_finished(), "still listening");
        fake.stopped.store(true, Ordering::SeqCst);
        fake.failures.store(1, Ordering::SeqCst);
        events.refresh();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(task.is_finished());
    }
}
