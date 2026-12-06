//! `GetTrayStatus`: the quick panel and the icon of the menu bar (SDD §14.15). A summary of
//! `GetSchematic` (tasks, copies and restores in progress, next copies, free space), the
//! notification centre (counts and the newest open alerts) and the pause. Reads only.

use std::collections::HashMap;
use std::sync::Arc;

use arka_time::SignedDuration;
use async_trait::async_trait;

use crate::background::BackgroundContext;
use crate::background::dto::{
    SchedulePauseDto, TrayDiskDto, TrayNextRunDto, TrayPlansDto, TrayRestoreDto, TrayRunDto,
    TrayStatusDto,
};
use crate::background::ports::SchedulePauseStore;
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::dto::{IdentityDto, LineState, timestamp};
use crate::error::AppError;
use crate::ops::alerts::engine::RESOLVED_RETENTION_DAYS;
use crate::ops::alerts::ports::{AlertFilter, AlertReader};
use crate::ports::{
    Clock, DestinationStore, PageRequest, RestoreRepository, SchematicReader, ServerRow,
};
use crate::queries::nodes::resource_node;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct GetTrayStatus;

impl GetTrayStatus {
    /// Open alerts in the panel ("Ver todas" leads to the rest).
    pub const LATEST_ALERTS: u32 = 3;
    /// Next scheduled copies in the panel.
    pub const NEXT_RUNS: usize = 3;
}

impl Query for GetTrayStatus {
    type Output = TrayStatusDto;
    const NAME: &'static str = "GetTrayStatus";
}

pub struct GetTrayStatusHandler {
    reader: Arc<dyn SchematicReader>,
    restores: Arc<dyn RestoreRepository>,
    destination: Arc<dyn DestinationStore>,
    alerts: Arc<dyn AlertReader>,
    pause: Arc<dyn SchedulePauseStore>,
    calendar: Arc<dyn FireCalendar>,
    clock: Arc<dyn Clock>,
}

impl GetTrayStatusHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, background: &BackgroundContext) -> Self {
        Self {
            reader: ctx.schematic.clone(),
            restores: ctx.restores.clone(),
            destination: ctx.destination.clone(),
            alerts: background.alerts.clone(),
            pause: background.pause.clone(),
            calendar: ctx.calendar.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

#[async_trait]
impl QueryHandler<GetTrayStatus> for GetTrayStatusHandler {
    async fn handle(&self, _: GetTrayStatus) -> Result<TrayStatusDto, AppError> {
        let now = self.clock.now();
        let servers = self.reader.servers().await?;
        let by_id: HashMap<_, &ServerRow> = servers.iter().map(|s| (s.id, s)).collect();
        let resources = self.reader.resources().await?;
        let restores = self.restores.list_active().await?;
        let restoring = crate::queries::restore_support::restoring_plans(&*self.restores).await?;

        let nodes: Vec<_> = resources
            .iter()
            .map(|r| {
                let mut node =
                    resource_node(r, by_id.get(&r.server_id).copied(), &*self.calendar, now);
                if restoring.contains(&node.id) {
                    node.line_state = LineState::Restoring;
                }
                (r, node)
            })
            .collect();
        let with = |state: LineState| nodes.iter().filter(|(_, n)| n.line_state == state).count();
        let plans = TrayPlansDto {
            total: count(nodes.len()),
            enabled: count(nodes.iter().filter(|(r, _)| r.enabled).count()),
            busy: count(with(LineState::Copying) + with(LineState::Restoring)),
            failed: count(with(LineState::Error)),
            warnings: count(with(LineState::Warning)),
            offline: count(with(LineState::Offline)),
        };
        let server_name = |id| {
            by_id
                .get(&id)
                .map_or_else(|| "servidor desconocido".to_owned(), |s| s.name.clone())
        };
        let identity = |id| {
            by_id
                .get(&id)
                .map_or_else(IdentityDto::accent, |s| s.identity())
        };

        let mut runs: Vec<_> = resources
            .iter()
            .filter_map(|r| {
                let active = r.active_run.filter(|a| a.state.is_active())?;
                Some(TrayRunDto {
                    run_id: active.run_id.to_string(),
                    plan_id: r.plan_id.to_string(),
                    plan_name: r.plan_name.clone(),
                    server_id: r.server_id.to_string(),
                    server_name: server_name(r.server_id),
                    kind: r.kind.into(),
                    identity: identity(r.server_id),
                })
            })
            .collect();
        // Run ids are UUID v7: ordered by creation.
        runs.sort_by(|a, b| a.run_id.cmp(&b.run_id));

        let restores = restores
            .iter()
            .map(|job| TrayRestoreDto {
                restore_id: job.id().to_string(),
                server_names: job.servers().into_iter().map(server_name).collect(),
                items: count(job.items().len()),
            })
            .collect();

        let mut next: Vec<_> = resources
            .iter()
            .filter(|r| r.enabled)
            .filter_map(|r| Some((r.next_run_at?, r)))
            .collect();
        next.sort_by_key(|(at, r)| (*at, r.plan_id));
        let next_runs = next
            .into_iter()
            .take(GetTrayStatus::NEXT_RUNS)
            .map(|(at, r)| TrayNextRunDto {
                plan_id: r.plan_id.to_string(),
                plan_name: r.plan_name.clone(),
                server_name: server_name(r.server_id),
                at: timestamp(at),
                identity: identity(r.server_id),
            })
            .collect();

        let resolved_after =
            now - SignedDuration::from_hours(24 * (i64::from(RESOLVED_RETENTION_DAYS)));
        let summary = self.alerts.counts(resolved_after).await?.into();
        let open = AlertFilter {
            open_only: true,
            ..AlertFilter::default()
        };
        let (latest, _) = self
            .alerts
            .list(&open, PageRequest::first(GetTrayStatus::LATEST_ALERTS))
            .await?;

        // An unplugged disk must not break the panel: it shows "Disco no conectado".
        let status = self.destination.status().await.ok();
        let disk = TrayDiskDto {
            mounted: status.as_ref().is_some_and(|s| s.mounted),
            free_bytes: status.as_ref().map_or(0, |s| s.free.bytes()),
            total_bytes: status.as_ref().map_or(0, |s| s.total.bytes()),
        };

        let pause = self
            .pause
            .get()
            .await?
            .filter(|p| p.is_active(now))
            .map(SchedulePauseDto::from);

        Ok(TrayStatusDto {
            plans,
            runs,
            restores,
            alerts: summary,
            latest_alerts: latest.into_iter().map(Into::into).collect(),
            next_runs,
            pause,
            disk,
        })
    }
}
