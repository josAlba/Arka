//! `PreviewRetime`: what dragging a block of the calendar to another time would do — the new
//! cron and its next 5 fires — or that the editor must open (SDD §14.16). Saving is an
//! ordinary `UpdatePlan` with the new schedule.

use arka_time::Timestamp;
use std::sync::Arc;

use arka_domain::shared::PlanId;
use arka_domain::tasks::{CronExpr, Schedule};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::daily::calendar::{Retime, retime};
use crate::daily::dto::RetimePreviewDto;
use crate::dto::timestamp;
use crate::error::AppError;
use crate::format;
use crate::ports::{Clock, PlanRepository};
use crate::support::{load_plan, parse_id, parse_time};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewRetime {
    pub plan_id: String,
    /// The occurrence that was dragged (RFC 3339).
    pub from: String,
    /// Where it was dropped (RFC 3339).
    pub to: String,
}

impl Query for PreviewRetime {
    type Output = RetimePreviewDto;
    const NAME: &'static str = "PreviewRetime";
}

pub struct PreviewRetimeHandler {
    plans: Arc<dyn PlanRepository>,
    calendar: Arc<dyn FireCalendar>,
    clock: Arc<dyn Clock>,
}

impl PreviewRetimeHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            calendar: ctx.calendar.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewRetime> for PreviewRetimeHandler {
    async fn handle(&self, q: PreviewRetime) -> Result<RetimePreviewDto, AppError> {
        let id: PlanId = parse_id(&q.plan_id)?;
        let plan = load_plan(&*self.plans, id).await?;
        let from = parse_time("from", Some(&q.from))?.unwrap_or_default();
        let to = parse_time("to", Some(&q.to))?.unwrap_or_default();
        let local = |at: Timestamp| {
            at.to_zoned_datetime(arka_time::TimeZone::system())
                .datetime()
        };
        Ok(match retime(plan.schedule(), local(from), local(to)) {
            Retime::Cron(cron) => {
                let schedule = Schedule::Cron(CronExpr::new(&cron)?);
                RetimePreviewDto {
                    supported: true,
                    schedule_label: Some(format::schedule_label(&schedule)),
                    next: self
                        .calendar
                        .upcoming(&schedule, self.clock.now(), 5)
                        .into_iter()
                        .map(timestamp)
                        .collect(),
                    cron: Some(cron),
                    reason: None,
                }
            }
            Retime::Complex(reason) => RetimePreviewDto {
                supported: false,
                cron: None,
                schedule_label: None,
                next: vec![],
                reason: Some(reason.to_owned()),
            },
        })
    }
}
