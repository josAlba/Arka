//! The controller of the tray ([`drive`]): asks `GetTrayStatus` whenever a relevant UI event
//! arrives (coalesced) and turns it into a [`TrayView`] and a still [`Glyph`]. It survives
//! transient errors of the query (logs and retries) and only ends when the backend has stopped.
//!
//! The icon never animates: a glyph with a coloured dot is redrawn only when the state changes
//! or when the macOS menu bar turns light or dark (checked every [`APPEARANCE_EVERY`] while such
//! a glyph is shown).

use arka_time::{TimeZone, Timestamp};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use arka_application::AppError;
use arka_application::background::dto::TrayStatusDto;
use arka_application::dto::RunProgressDto;
use tokio::sync::Notify;

use super::icon::{Glyph, MenuBar};
use super::state::{IconState, TrayView, view};
use crate::events::{UiEmitter, UiEvent};

/// Wait before asking again after an error.
pub const RETRY_AFTER: Duration = Duration::from_secs(5);
/// Bursts of events are coalesced.
pub const COALESCE: Duration = Duration::from_millis(250);
/// While copying, the texts (percentage) follow the progress this often.
pub const TEXT_EVERY: Duration = Duration::from_secs(1);
/// While a dot is shown on macOS, the appearance of the menu bar is checked this often.
pub const APPEARANCE_EVERY: Duration = Duration::from_secs(2);

/// Listens to the UI events to know when the tray must refresh.
#[derive(Debug, Default)]
pub struct TrayEmitter {
    dirty: Notify,
    active: AtomicUsize,
    restoring: AtomicUsize,
    progress: Mutex<Vec<RunProgressDto>>,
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
            | UiEvent::TransferProgress(_)
            | UiEvent::UpdateStatus(_) => {}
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
    /// The image: `bar` is `Some` when the glyph is drawn for the menu bar (macOS, a glyph with
    /// a dot), `None` otherwise.
    fn show(&self, glyph: Glyph, bar: Option<MenuBar>);
    /// The appearance of the menu bar, where a coloured icon depends on it (macOS); `None`
    /// elsewhere. Asked only while a glyph with a dot is shown.
    fn menu_bar(&self) -> Option<MenuBar> {
        None
    }
}

/// The glyph of a state of the icon.
#[must_use]
pub const fn glyph_of(state: IconState) -> Glyph {
    match state {
        IconState::Copying => Glyph::Copying,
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
    let mut shown: Option<(Glyph, Option<MenuBar>)> = None;
    let mut status: Option<TrayStatusDto> = None;
    let mut failures = 0u32;
    let mut retry = false;
    let mut text_due = tokio::time::Instant::now() + TEXT_EVERY;
    events.dirty.notify_one();
    loop {
        let copying = last_view
            .as_ref()
            .is_some_and(|v| v.icon == IconState::Copying);
        let watch_bar = matches!(shown, Some((_, Some(_))));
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
            }
            () = tokio::time::sleep_until(text_due), if copying => {
                text_due = tokio::time::Instant::now() + TEXT_EVERY;
            }
            () = tokio::time::sleep(APPEARANCE_EVERY), if watch_bar => {}
            () = tokio::time::sleep(RETRY_AFTER), if retry => {
                retry = false;
                events.dirty.notify_one();
                continue;
            }
        }
        let Some(current) = &status else {
            continue;
        };
        let next = view(
            current,
            &events.progress(),
            &Timestamp::now().to_zoned_datetime(TimeZone::system()),
        );
        if last_view.as_ref() != Some(&next) {
            surface.update(&next);
        }
        if next.icon == IconState::Copying && !copying {
            text_due = tokio::time::Instant::now() + TEXT_EVERY;
        }
        let glyph = glyph_of(next.icon);
        let bar = if glyph.dot().is_some() {
            surface.menu_bar()
        } else {
            None
        };
        if shown != Some((glyph, bar)) {
            surface.show(glyph, bar);
            shown = Some((glyph, bar));
        }
        last_view = Some(next);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use std::sync::atomic::AtomicBool;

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

    /// A glyph and the menu bar it was drawn for.
    type Shown = (Glyph, Option<MenuBar>);

    /// Records what the controller shows. `bar` simulates the macOS menu bar (`None`: a
    /// platform where the icon does not depend on it).
    #[derive(Clone, Default)]
    struct Recorder {
        views: Arc<Mutex<Vec<TrayView>>>,
        shown: Arc<Mutex<Vec<Shown>>>,
        bar: Arc<Mutex<Option<MenuBar>>>,
        bar_reads: Arc<AtomicUsize>,
    }

    impl Recorder {
        fn last_glyph(&self) -> Option<Glyph> {
            self.shown.lock().unwrap().last().map(|(g, _)| *g)
        }

        fn last_shown(&self) -> Option<Shown> {
            self.shown.lock().unwrap().last().copied()
        }

        fn shows(&self) -> usize {
            self.shown.lock().unwrap().len()
        }

        fn last_view(&self) -> TrayView {
            self.views.lock().unwrap().last().cloned().unwrap()
        }
    }

    impl TraySurface for Recorder {
        fn update(&self, view: &TrayView) {
            self.views.lock().unwrap().push(view.clone());
        }

        fn show(&self, glyph: Glyph, bar: Option<MenuBar>) {
            self.shown.lock().unwrap().push((glyph, bar));
        }

        fn menu_bar(&self) -> Option<MenuBar> {
            self.bar_reads.fetch_add(1, Ordering::SeqCst);
            *self.bar.lock().unwrap()
        }
    }

    fn start(fake: &Arc<Fake>, rec: &Recorder) -> (Arc<TrayEmitter>, tokio::task::JoinHandle<()>) {
        let events = Arc::new(TrayEmitter::new());
        let task = tokio::spawn(drive(fake.clone(), rec.clone(), events.clone()));
        (events, task)
    }

    /// Every state on screen, one after the other, with its priority; one still image each.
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
        // Copying beats everything, with a still image: shown once, never animated.
        s.runs.push(run("shop"));
        fake.set(s.clone());
        events.refresh();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(rec.last_glyph(), Some(Glyph::Copying));
        assert_eq!(rec.last_view().icon, IconState::Copying);
        let shows = rec.shows();
        tokio::time::sleep(Duration::from_secs(10)).await;
        assert_eq!(rec.shows(), shows, "no frames while copying");
        // Back to critical when the copy ends.
        s.runs.clear();
        fake.set(s.clone());
        events.refresh();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(rec.last_glyph(), Some(Glyph::Critical));
        let shows = rec.shows();
        events.refresh();
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(rec.shows(), shows, "the same state is not drawn again");
    }

    /// macOS: a glyph with a dot follows the menu bar; the template states do not ask for it.
    #[tokio::test(start_paused = true)]
    async fn the_dot_follows_the_menu_bar() {
        let fake = Arc::new(Fake::default());
        let rec = Recorder::default();
        *rec.bar.lock().unwrap() = Some(MenuBar::Light);
        let (events, _task) = start(&fake, &rec);
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(rec.last_shown(), Some((Glyph::Idle, None)));
        assert_eq!(
            rec.bar_reads.load(Ordering::SeqCst),
            0,
            "a template needs no bar"
        );

        let mut s = status();
        s.runs.push(run("shop"));
        fake.set(s.clone());
        events.refresh();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(
            rec.last_shown(),
            Some((Glyph::Copying, Some(MenuBar::Light)))
        );
        let shows = rec.shows();
        // The bar turns dark (system theme or wallpaper): redrawn within a few seconds.
        *rec.bar.lock().unwrap() = Some(MenuBar::Dark);
        tokio::time::sleep(APPEARANCE_EVERY * 2).await;
        assert_eq!(
            rec.last_shown(),
            Some((Glyph::Copying, Some(MenuBar::Dark)))
        );
        assert_eq!(rec.shows(), shows + 1, "once per change");
        // Also with nothing else happening (no copy: no text ticks).
        s.runs.clear();
        s.alerts.open = 1;
        s.alerts.open_critical = 1;
        fake.set(s);
        events.refresh();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(
            rec.last_shown(),
            Some((Glyph::Critical, Some(MenuBar::Dark)))
        );
        *rec.bar.lock().unwrap() = Some(MenuBar::Light);
        tokio::time::sleep(APPEARANCE_EVERY * 2).await;
        assert_eq!(
            rec.last_shown(),
            Some((Glyph::Critical, Some(MenuBar::Light)))
        );
    }

    /// Green while copying or restoring, red with a critical alert, amber with a warning, the
    /// pause bars when paused and the plain ship otherwise.
    #[test]
    fn every_state_has_its_dot() {
        use super::super::icon::{DOT_ERR, DOT_OK, DOT_WARN};
        assert_eq!(glyph_of(IconState::Copying).dot(), Some(DOT_OK));
        assert_eq!(glyph_of(IconState::Critical).dot(), Some(DOT_ERR));
        assert_eq!(glyph_of(IconState::Warning).dot(), Some(DOT_WARN));
        assert_eq!(glyph_of(IconState::Paused), Glyph::Paused);
        assert_eq!(glyph_of(IconState::Idle).dot(), None);
        // A restore alone is "copying" too.
        let mut s = status();
        s.restores
            .push(arka_application::background::dto::TrayRestoreDto {
                restore_id: "r".into(),
                server_names: vec!["web-01".into()],
                items: 1,
            });
        let v = view(
            &s,
            &[],
            &Timestamp::now().to_zoned_datetime(TimeZone::system()),
        );
        assert_eq!(glyph_of(v.icon).dot(), Some(DOT_OK));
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
        assert_eq!(
            rec.shows(),
            1,
            "the image does not change with the percentage"
        );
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
