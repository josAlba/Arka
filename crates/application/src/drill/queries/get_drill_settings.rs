//! `GetDrillSettings`: Ajustes → Prueba de restauración. The global schedule and test
//! server, the quiet hours where the scheduled drills run, every task with its own settings,
//! its last drill and when the next one is due, and the servers that can be test servers.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::drill::DrillContext;
use crate::drill::convert::{cadence_dto, engines, test_server_dto};
use crate::drill::dto::{DrillSettingsDto, PlanDrillDto, TestServerCandidateDto};
use crate::drill::scheduler::next_due;
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, ServerRepository, SettingsRepository};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDrillSettings {}

impl Query for GetDrillSettings {
    type Output = DrillSettingsDto;
    const NAME: &'static str = "GetDrillSettings";
}

pub struct GetDrillSettingsHandler {
    plans: Arc<dyn PlanRepository>,
    servers: Arc<dyn ServerRepository>,
    settings: Arc<dyn SettingsRepository>,
    clock: Arc<dyn Clock>,
    drill: DrillContext,
}

impl GetDrillSettingsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, drill: &DrillContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            servers: ctx.servers.clone(),
            settings: ctx.settings.clone(),
            clock: ctx.clock.clone(),
            drill: drill.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetDrillSettings> for GetDrillSettingsHandler {
    async fn handle(&self, _q: GetDrillSettings) -> Result<DrillSettingsDto, AppError> {
        let global = self.drill.store.settings().await?;
        let own = self.drill.store.plans().await?;
        let last = self.drill.repository.last_by_plan().await?;
        let window = self.settings.get().await?.verification;
        let servers = self.servers.list().await?;
        let now = self.clock.now();
        let server_name = |id| {
            servers
                .iter()
                .find(|s| s.id() == id)
                .map(|s| s.name().as_str().to_owned())
                .unwrap_or_default()
        };
        let mut plans: Vec<PlanDrillDto> = self
            .plans
            .list()
            .await?
            .into_iter()
            .filter(|p| !p.is_deleted())
            .map(|p| {
                let mine = own.get(&p.id()).copied().unwrap_or_default();
                let cadence = mine.cadence.resolve(global.cadence());
                let previous = last.get(&p.id()).copied();
                PlanDrillDto {
                    plan_id: p.id().to_string(),
                    plan_name: p.name().as_str().to_owned(),
                    server_id: p.server_id().to_string(),
                    server_name: server_name(p.server_id()),
                    kind: p.source().kind().as_str().to_owned(),
                    cadence: cadence_dto(mine.cadence),
                    test_server: test_server_dto(mine.test_server),
                    effective_every_days: cadence.days(),
                    last_drill_at: previous.map(|l| timestamp(l.at)),
                    next_due_at: next_due(cadence, previous, now).map(timestamp),
                }
            })
            .collect();
        plans.sort_by(|a, b| (&a.server_name, &a.plan_name).cmp(&(&b.server_name, &b.plan_name)));
        let mut test_servers: Vec<TestServerCandidateDto> = servers
            .iter()
            .filter_map(|s| {
                let engines = engines(s);
                (!engines.is_empty()).then(|| TestServerCandidateDto {
                    server_id: s.id().to_string(),
                    name: s.name().as_str().to_owned(),
                    engines,
                })
            })
            .collect();
        test_servers.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(DrillSettingsDto {
            enabled: global.enabled,
            every_days: global.every_days,
            test_server_id: global.test_server.map(|s| s.to_string()),
            window_start_hour: window.window_start_hour,
            window_end_hour: window.window_end_hour,
            plans,
            test_servers,
        })
    }
}
