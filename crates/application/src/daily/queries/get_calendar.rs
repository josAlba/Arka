//! `GetCalendar`: the "Calendario" tab of Tareas (SDD §14.16) — every task with its
//! scheduled copies in the range (as wide as their average duration), the copies that
//! already happened with their outcome, the overlaps and the pause and verification bands.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use arka_domain::shared::PlanId;
use arka_domain::tasks::Schedule;
use arka_time::civil::{Date, Time};
use arka_time::{SignedDuration, TimeZone, Timestamp};
use async_trait::async_trait;

use crate::background::ports::SchedulePauseStore;
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::daily::DailyContext;
use crate::daily::calendar::{Block, Retime, occurrences, overlaps, retime, written_destinations};
use crate::daily::dto::{
    CalendarBandDto, CalendarBlockDto, CalendarBlockKindDto, CalendarDto, CalendarLaneDto,
    CalendarOverlapDto, CalendarPlanDto, RetimeSupportDto,
};
use crate::daily::ports::{DailyReader, SpanOutcome};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::format;
use crate::ports::{Clock, PlanRepository, SchematicReader, SettingsRepository};
use crate::support::parse_time;

/// The duration assumed for a task that never copied.
pub const ESTIMATED_DURATION: Duration = Duration::from_secs(10 * 60);
/// At most this many scheduled copies per task in a range.
const MAX_PER_PLAN: usize = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetCalendar {
    /// RFC 3339; at most 31 days.
    pub from: String,
    pub to: String,
}

impl Query for GetCalendar {
    type Output = CalendarDto;
    const NAME: &'static str = "GetCalendar";

    fn validate(&self) -> Result<(), AppError> {
        let from = parse_time("from", Some(&self.from))?;
        let to = parse_time("to", Some(&self.to))?;
        match (from, to) {
            (Some(f), Some(t)) if f < t && t - f <= SignedDuration::from_hours(744) => Ok(()),
            _ => Err(AppError::Validation(
                arka_domain::DomainError::InvalidValue {
                    field: "range",
                    reason: "from < to, at most 31 days".into(),
                },
            )),
        }
    }
}

pub struct GetCalendarHandler {
    schematic: Arc<dyn SchematicReader>,
    plans: Arc<dyn PlanRepository>,
    settings: Arc<dyn SettingsRepository>,
    reader: Arc<dyn DailyReader>,
    pause: Arc<dyn SchedulePauseStore>,
    calendar: Arc<dyn FireCalendar>,
    clock: Arc<dyn Clock>,
}

impl GetCalendarHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            schematic: ctx.schematic.clone(),
            plans: ctx.plans.clone(),
            settings: ctx.settings.clone(),
            reader: daily.reader.clone(),
            pause: daily.pause.clone(),
            calendar: ctx.calendar.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

/// Whether dragging works for this schedule.
#[must_use]
pub fn retime_support(schedule: &Schedule) -> RetimeSupportDto {
    match schedule {
        // "Al conectarlo" has no time to drag: it copies when its volume is plugged in.
        Schedule::Manual | Schedule::WhenConnected { .. } => RetimeSupportDto::None,
        Schedule::Interval(_) => RetimeSupportDto::Editor,
        Schedule::Cron(_) => {
            let probe = Date::new(2026, 1, 5).unwrap_or_default().at(3, 0, 0, 0);
            match retime(schedule, probe, probe + SignedDuration::from_hours(1)) {
                Retime::Cron(_) => RetimeSupportDto::Drag,
                Retime::Complex(_) => RetimeSupportDto::Editor,
            }
        }
    }
}

/// The lane of a task: timed, "Al conectarlo" (its own band, SDD §14.16) or manual.
#[must_use]
pub fn lane_of(schedule: &Schedule) -> CalendarLaneDto {
    match schedule {
        Schedule::Manual => CalendarLaneDto::Manual,
        Schedule::WhenConnected { .. } => CalendarLaneDto::OnConnect,
        Schedule::Cron(_) | Schedule::Interval(_) => CalendarLaneDto::Scheduled,
    }
}

/// The verification window of every local day that touches `[from, to)`.
fn verification_bands(
    start_hour: u8,
    end_hour: u8,
    from: Timestamp,
    to: Timestamp,
) -> Vec<CalendarBandDto> {
    let mut out = Vec::new();
    let local = TimeZone::system();
    let first = from
        .to_zoned_datetime(local.clone())
        .date()
        .yesterday()
        .unwrap_or_else(|_| from.to_zoned_datetime(local.clone()).date());
    let last = to.to_zoned_datetime(local.clone()).date();
    let mut day = first;
    let zoned = |day: Date, time: Time| {
        day.to_datetime(time)
            .to_zoned_datetime(local.clone())
            .ok()
            .map(|z| z.timestamp())
    };
    while day <= last {
        let start_time = i8::try_from(start_hour.min(23))
            .ok()
            .and_then(|h| Time::new(h, 0, 0, 0).ok());
        let end_day = if end_hour <= start_hour {
            day.tomorrow().unwrap_or(day)
        } else {
            day
        };
        let end_time = i8::try_from(end_hour.min(23))
            .ok()
            .and_then(|h| Time::new(h, 0, 0, 0).ok());
        if let (Some(s), Some(e)) = (start_time, end_time)
            && let (Some(s), Some(e)) = (zoned(day, s), zoned(end_day, e))
            && e > from
            && s < to
        {
            out.push(CalendarBandDto {
                kind: "verification".into(),
                start: timestamp(s.max(from)),
                end: timestamp(e.min(to)),
            });
        }
        day = day.tomorrow().unwrap_or(day);
    }
    out
}

#[async_trait]
impl QueryHandler<GetCalendar> for GetCalendarHandler {
    #[allow(clippy::too_many_lines)]
    async fn handle(&self, q: GetCalendar) -> Result<CalendarDto, AppError> {
        let from = parse_time("from", Some(&q.from))?.unwrap_or_default();
        let to = parse_time("to", Some(&q.to))?.unwrap_or_default();
        let now = self.clock.now();
        let resources = self.schematic.resources().await?;
        let servers = self.schematic.servers().await?;
        let groups = self.schematic.server_groups().await?;
        let settings = self.settings.get().await?;
        let averages = self.reader.average_durations(10).await?;
        let runs = self.reader.runs_between(from, to).await?;
        // Where each plan writes: its primary and its copies (SDD §14.16, "mismo destino").
        let targets: HashMap<PlanId, Vec<String>> = self
            .plans
            .list()
            .await?
            .iter()
            .map(|p| (p.id(), written_destinations(p.targets())))
            .collect();
        let destinations = |plan: &PlanId| targets.get(plan).cloned().unwrap_or_default();

        let mut plans = Vec::new();
        let mut blocks = Vec::new();
        let mut model = Vec::new();
        for r in &resources {
            let Some(server) = servers.iter().find(|s| s.id == r.server_id) else {
                continue;
            };
            let group = server
                .group_id
                .and_then(|g| groups.iter().find(|x| x.id == g));
            let (average, estimated) = averages
                .get(&r.plan_id)
                .map_or((ESTIMATED_DURATION, true), |d| (*d, false));
            let span = arka_time::signed_from_std(average.max(Duration::from_secs(60)));
            plans.push(CalendarPlanDto {
                plan_id: r.plan_id.to_string(),
                plan_name: r.plan_name.clone(),
                server_id: server.id.to_string(),
                server_name: server.name.clone(),
                group_id: group.map(|g| g.id.to_string()),
                group_name: group.map(|g| g.name.clone()),
                identity: server.identity(),
                enabled: r.enabled,
                lane: lane_of(&r.schedule),
                schedule_label: format::schedule_label(&r.schedule),
                cron: match &r.schedule {
                    Schedule::Cron(c) => Some(c.as_str().to_owned()),
                    _ => None,
                },
                retime: retime_support(&r.schedule),
                average_secs: average.as_secs(),
                estimated,
            });
            // Scheduled copies from now on (the past shows what really happened).
            if r.enabled && lane_of(&r.schedule) == CalendarLaneDto::Scheduled {
                let start = from.max(now);
                if start < to {
                    let fires = occurrences(
                        |after, n| self.calendar.upcoming(&r.schedule, after, n),
                        start,
                        to,
                        MAX_PER_PLAN,
                    );
                    for at in fires {
                        blocks.push(CalendarBlockDto {
                            plan_id: r.plan_id.to_string(),
                            start: timestamp(at),
                            end: timestamp(at + span),
                            kind: CalendarBlockKindDto::Scheduled,
                            run_id: None,
                        });
                        model.push(Block {
                            plan_id: r.plan_id,
                            server_id: r.server_id,
                            start: at,
                            end: at + span,
                            destinations: destinations(&r.plan_id),
                        });
                    }
                }
            }
        }
        for run in &runs {
            if !resources.iter().any(|r| r.plan_id == run.plan_id) {
                continue;
            }
            let end = run
                .finished_at
                .unwrap_or(now)
                .max(run.started_at + SignedDuration::from_secs(30));
            blocks.push(CalendarBlockDto {
                plan_id: run.plan_id.to_string(),
                start: timestamp(run.started_at),
                end: timestamp(end),
                kind: match run.outcome {
                    SpanOutcome::Succeeded => CalendarBlockKindDto::Succeeded,
                    SpanOutcome::Warning => CalendarBlockKindDto::Warning,
                    SpanOutcome::Failed => CalendarBlockKindDto::Failed,
                    SpanOutcome::Cancelled => CalendarBlockKindDto::Cancelled,
                    SpanOutcome::Running => CalendarBlockKindDto::Running,
                },
                run_id: Some(run.run_id.to_string()),
            });
            if run.outcome == SpanOutcome::Running {
                model.push(Block {
                    plan_id: run.plan_id,
                    server_id: run.server_id,
                    start: run.started_at,
                    end,
                    destinations: destinations(&run.plan_id),
                });
            }
        }
        blocks.sort_by(|a, b| a.start.cmp(&b.start));
        let found = overlaps(
            &model,
            &|server| usize::from(settings.server_limit(server)),
            usize::from(settings.max_concurrent_runs),
        );
        let mut bands = Vec::new();
        if let Some(pause) = self.pause.get().await?
            && pause.is_active(now)
        {
            let end = pause.until.unwrap_or(to).min(to);
            if end > from {
                bands.push(CalendarBandDto {
                    kind: "pause".into(),
                    start: timestamp(pause.since.max(from)),
                    end: timestamp(end),
                });
            }
        }
        if settings.verification.enabled {
            bands.extend(verification_bands(
                settings.verification.window_start_hour,
                settings.verification.window_end_hour,
                from,
                to,
            ));
        }
        Ok(CalendarDto {
            from: timestamp(from),
            to: timestamp(to),
            now: timestamp(now),
            plans,
            blocks,
            overlaps: found
                .into_iter()
                .map(|o| CalendarOverlapDto {
                    kind: o.kind.as_str().to_owned(),
                    start: timestamp(o.start),
                    end: timestamp(o.end),
                    plan_ids: o.plans.iter().map(ToString::to_string).collect(),
                    server_id: o.server_id.map(|s| s.to_string()),
                    destination: o.destination,
                    limit: u32::try_from(o.limit).unwrap_or(u32::MAX),
                })
                .collect(),
            bands,
            max_concurrent_runs: u32::from(settings.max_concurrent_runs),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn when_connected_tasks_get_their_own_lane_and_cannot_be_dragged() {
        let on_connect = Schedule::when_connected();
        assert_eq!(lane_of(&on_connect), CalendarLaneDto::OnConnect);
        assert_eq!(retime_support(&on_connect), RetimeSupportDto::None);
        assert_eq!(lane_of(&Schedule::Manual), CalendarLaneDto::Manual);
        assert_eq!(
            lane_of(&Schedule::Interval(
                arka_domain::tasks::ScheduleInterval::new(Duration::from_secs(3600)).unwrap()
            )),
            CalendarLaneDto::Scheduled
        );
    }
}
