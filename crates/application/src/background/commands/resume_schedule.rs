//! `ResumeSchedule`: ends the pause. The copies due during it are misfires: each task applies
//! its policy (`RunOnce` launches one, `Skip` drops them, SDD §10.1).

use std::sync::Arc;

use async_trait::async_trait;

use crate::background::BackgroundContext;
use crate::background::ports::SchedulePauseStore;
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::Clock;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct ResumeSchedule;

impl Command for ResumeSchedule {
    /// Whether there was a pause to end.
    type Output = bool;
    const NAME: &'static str = "ResumeSchedule";
    const TRANSACTIONAL: bool = false;
}

pub struct ResumeScheduleHandler {
    pause: Arc<dyn SchedulePauseStore>,
    activity: Arc<dyn ActivityRecorder>,
    clock: Arc<dyn Clock>,
}

impl ResumeScheduleHandler {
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
impl CommandHandler<ResumeSchedule> for ResumeScheduleHandler {
    async fn handle(&self, _: ResumeSchedule) -> Result<bool, AppError> {
        let now = self.clock.now();
        // An expired pause ends by itself (the scheduler records it): nothing to resume.
        let Some(pause) = self.pause.get().await?.filter(|p| p.is_active(now)) else {
            self.pause.set(None).await?;
            return Ok(false);
        };
        self.pause.set(None).await?;
        if let Err(e) = self
            .activity
            .record(
                now,
                ActivityCategory::System,
                ActivityLevel::Info,
                "schedule.resumed",
                "Copias programadas reanudadas".to_owned(),
            )
            .await
        {
            tracing::warn!(error = %e, "resume not recorded in the activity log");
        }
        tracing::info!(since = %pause.since, "scheduled copies resumed");
        Ok(true)
    }
}
