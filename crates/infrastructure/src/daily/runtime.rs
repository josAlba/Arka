//! The background work of the daily operations: the periodic report (SDD §10.14) and the
//! wake-up before the next scheduled copy (SDD §10.13).

use std::sync::Arc;
use std::time::Duration;

use arka_application::context::FireCalendar;
use arka_application::daily::conditions::next_wake;
use arka_application::daily::ports::{DailyStore, PowerConditions};
use arka_application::daily::report::{report_due, report_period};
use arka_application::daily::report_service::ReportService;
use arka_application::dto::{ActivityCategory, ActivityLevel};
use arka_application::ops::ports::ActivityRecorder;
use arka_application::ports::{Clock, PlanRepository};
use arka_time::{TimeZone, Timestamp};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// How often the report and the wake-up are reconsidered.
pub const DAILY_TICK: Duration = Duration::from_secs(60);

/// Sends the report when due. The first start sets a baseline (no report right away).
pub struct ReportScheduler {
    pub service: ReportService,
    pub store: Arc<dyn DailyStore>,
    pub activity: Arc<dyn ActivityRecorder>,
    pub clock: Arc<dyn Clock>,
}

impl ReportScheduler {
    /// One check. Returns whether a report went out.
    pub async fn tick(&self) -> bool {
        let now = self.clock.now();
        let settings = match self.store.settings().await {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "report settings unavailable");
                return false;
            }
        };
        let last = match self.store.report_sent_at().await {
            Ok(Some(last)) => last,
            Ok(None) => {
                if let Err(e) = self.store.set_report_sent_at(now).await {
                    tracing::warn!(error = %e, "report baseline not stored");
                }
                return false;
            }
            Err(e) => {
                tracing::warn!(error = %e, "last report unknown");
                return false;
            }
        };
        if !report_due(&settings.report, last, now, &TimeZone::system()) {
            return false;
        }
        // Stored first: a report that fails is not retried every minute.
        if let Err(e) = self.store.set_report_sent_at(now).await {
            tracing::warn!(error = %e, "report date not stored");
            return false;
        }
        let (from, to) = report_period(settings.report.frequency, now);
        let report = match self.service.build(from, to).await {
            Ok(r) => r,
            Err(e) => {
                tracing::warn!(error = %e, "report not built");
                return false;
            }
        };
        let delivery = self.service.send(&report, &settings.report).await;
        let (level, message) = if delivery.errors.is_empty() {
            (ActivityLevel::Info, "Informe periódico enviado".to_owned())
        } else {
            (
                ActivityLevel::Warn,
                format!(
                    "Informe periódico enviado con errores: {}",
                    delivery.errors.join("; ")
                ),
            )
        };
        if let Err(e) = self
            .activity
            .record(
                now,
                ActivityCategory::System,
                level,
                "daily.report_sent",
                message,
            )
            .await
        {
            tracing::warn!(error = %e, "activity entry not recorded");
        }
        true
    }

    pub fn spawn(self, every: Duration, cancel: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(every);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    _ = ticker.tick() => {}
                }
                self.tick().await;
            }
        })
    }
}

/// Keeps one wake-up scheduled 2 minutes before the next scheduled copy, while the setting
/// is on (SDD §10.13).
pub struct WakePlanner {
    pub plans: Arc<dyn PlanRepository>,
    pub calendar: Arc<dyn FireCalendar>,
    pub store: Arc<dyn DailyStore>,
    pub power: Arc<dyn PowerConditions>,
    pub clock: Arc<dyn Clock>,
    pub scheduled: tokio::sync::Mutex<Option<Timestamp>>,
}

impl WakePlanner {
    /// One pass: (re)schedules or cancels. Returns the wake-up in place.
    pub async fn tick(&self) -> Option<Timestamp> {
        let enabled = self.store.settings().await.is_ok_and(|s| s.wake_for_copies);
        let mut scheduled = self.scheduled.lock().await;
        let wanted = if enabled {
            match self.plans.list().await {
                Ok(plans) => next_wake(&plans, &*self.calendar, self.clock.now()),
                Err(e) => {
                    tracing::warn!(error = %e, "plans unavailable for the wake-up");
                    return *scheduled;
                }
            }
        } else {
            None
        };
        if wanted == *scheduled {
            return wanted;
        }
        match wanted {
            Some(at) => match self.power.schedule_wake(at).await {
                Ok(()) => {
                    tracing::info!(at = %at, "wake-up scheduled before the next copy");
                    *scheduled = Some(at);
                }
                Err(e) => {
                    // Ajustes shows why (capabilities); tried again on the next change.
                    tracing::warn!(error = %e, "wake-up not scheduled");
                    *scheduled = Some(at);
                }
            },
            None => {
                if let Err(e) = self.power.cancel_wake().await {
                    tracing::warn!(error = %e, "wake-up not cancelled");
                }
                *scheduled = None;
            }
        }
        *scheduled
    }

    pub fn spawn(self: Arc<Self>, every: Duration, cancel: CancellationToken) -> JoinHandle<()> {
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(every);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    biased;
                    () = cancel.cancelled() => break,
                    _ = ticker.tick() => {}
                }
                self.tick().await;
            }
            // Arka stops: no wake-up for a copy nobody will make.
            let _ = self.power.cancel_wake().await;
        })
    }
}
