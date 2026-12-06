//! `PauseSchedule(until?)`: the scheduler launches no scheduled copy until `until` (or until
//! `ResumeSchedule`). "Copiar ahora" and the copies in progress are not affected (SDD §14.15).

use std::sync::Arc;

use arka_domain::DomainError;
use arka_time::SignedDuration;
use async_trait::async_trait;

use crate::background::BackgroundContext;
use crate::background::ports::{SchedulePause, SchedulePauseStore};
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::Clock;
use crate::support::parse_time;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PauseSchedule {
    /// RFC 3339; absent: until the user resumes. Must be in the future.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub until: Option<String>,
}

impl PauseSchedule {
    /// The longest pause with an end (a year): anything longer is "hasta que las reanude".
    pub const MAX_DAYS: i64 = 366;
}

impl Command for PauseSchedule {
    type Output = ();
    const NAME: &'static str = "PauseSchedule";
    // The scheduler must see the pause at once (the store is not transactional).
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_time("until", self.until.as_deref()).map(drop)
    }
}

/// "durante 1 h", "durante 2 h 30 min", "durante 3 días".
#[must_use]
pub fn duration_label(span: SignedDuration) -> String {
    // Rounded: a pause chosen as "1 h" a few seconds ago still reads "1 h".
    let minutes = ((span.as_secs() + 30) / 60).max(1);
    if minutes < 60 {
        return format!("durante {minutes} min");
    }
    let hours = minutes / 60;
    let rest = minutes % 60;
    if hours < 48 {
        if rest == 0 {
            format!("durante {hours} h")
        } else {
            format!("durante {hours} h {rest} min")
        }
    } else {
        format!("durante {} días", (minutes + 12 * 60) / (24 * 60))
    }
}

pub struct PauseScheduleHandler {
    pause: Arc<dyn SchedulePauseStore>,
    activity: Arc<dyn ActivityRecorder>,
    clock: Arc<dyn Clock>,
}

impl PauseScheduleHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, background: &BackgroundContext) -> Self {
        Self {
            pause: background.pause.clone(),
            activity: background.activity.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<PauseSchedule> for PauseScheduleHandler {
    async fn handle(&self, cmd: PauseSchedule) -> Result<(), AppError> {
        let now = self.clock.now();
        let until = parse_time("until", cmd.until.as_deref())?;
        if let Some(until) = until {
            if until <= now {
                return Err(DomainError::InvalidValue {
                    field: "until",
                    reason: "must be in the future".to_owned(),
                }
                .into());
            }
            if until - now > SignedDuration::from_hours(24 * (PauseSchedule::MAX_DAYS)) {
                return Err(DomainError::InvalidValue {
                    field: "until",
                    reason: "a pause lasts a year at most".to_owned(),
                }
                .into());
            }
        }
        // Pausing again keeps when the pause started (only the end moves).
        let since = match self.pause.get().await? {
            Some(previous) if previous.is_active(now) => previous.since,
            _ => now,
        };
        self.pause.set(Some(SchedulePause { since, until })).await?;
        let message = match until {
            Some(until) => format!(
                "Copias programadas en pausa {}",
                duration_label(until - now)
            ),
            None => "Copias programadas en pausa hasta que se reanuden".to_owned(),
        };
        if let Err(e) = self
            .activity
            .record(
                now,
                ActivityCategory::System,
                ActivityLevel::Info,
                "schedule.paused",
                message,
            )
            .await
        {
            tracing::warn!(error = %e, "pause not recorded in the activity log");
        }
        tracing::info!(until = ?until, "scheduled copies paused");
        Ok(())
    }
}
