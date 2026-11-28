//! `PreviewSchedule`: label and next fires of a schedule (wizard, live).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::commands::inputs::ScheduleInput;
use crate::context::{AppContext, FireCalendar};
use crate::dto::{SchedulePreviewDto, timestamp};
use crate::error::AppError;
use crate::format;
use crate::ports::Clock;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewSchedule {
    pub schedule: ScheduleInput,
    /// Default 5, at most 50.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub count: Option<u32>,
}

impl PreviewSchedule {
    pub const DEFAULT_COUNT: u32 = 5;
    pub const MAX_COUNT: u32 = 50;
}

impl Query for PreviewSchedule {
    type Output = SchedulePreviewDto;
    const NAME: &'static str = "PreviewSchedule";

    fn validate(&self) -> Result<(), AppError> {
        self.schedule.parse().map(drop)
    }
}

pub struct PreviewScheduleHandler {
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn FireCalendar>,
}

impl PreviewScheduleHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewSchedule> for PreviewScheduleHandler {
    async fn handle(&self, query: PreviewSchedule) -> Result<SchedulePreviewDto, AppError> {
        let schedule = query.schedule.parse()?;
        let count = query
            .count
            .unwrap_or(PreviewSchedule::DEFAULT_COUNT)
            .min(PreviewSchedule::MAX_COUNT);
        let count = usize::try_from(count).unwrap_or(5);
        Ok(SchedulePreviewDto {
            label: format::schedule_label(&schedule),
            next_runs: self
                .calendar
                .upcoming(&schedule, self.clock.now(), count)
                .into_iter()
                .map(timestamp)
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::TestEnv;

    #[test]
    fn previews_next_five_fires() {
        let env = TestEnv::new(); // now = 2026-11-26 03:15 UTC
        let dto = block_on(env.queries().ask(PreviewSchedule {
            schedule: ScheduleInput::Cron {
                expr: "0 4 * * *".into(),
            },
            count: None,
        }))
        .unwrap();
        assert_eq!(dto.label, "Cada día a las 04:00");
        assert_eq!(dto.next_runs.len(), 5);
        assert_eq!(dto.next_runs[0], "2026-11-26T04:00:00Z");
        assert_eq!(dto.next_runs[4], "2026-11-30T04:00:00Z");
        let manual = block_on(env.queries().ask(PreviewSchedule {
            schedule: ScheduleInput::Manual,
            count: Some(3),
        }))
        .unwrap();
        assert!(manual.next_runs.is_empty());
        let err = block_on(env.queries().ask(PreviewSchedule {
            schedule: ScheduleInput::Interval { every_secs: 60 },
            count: None,
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.scheduleTooFrequent");
    }
}
