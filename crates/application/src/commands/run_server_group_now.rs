//! `RunServerGroupNow`: "Copiar todo ahora" of a group. Runs `RunPlanNow` for every enabled
//! task of its servers; the ones already copying are recorded as `Skipped`.

use std::sync::Arc;

use arka_domain::shared::ServerGroupId;
use async_trait::async_trait;

use super::group_plans::plans_of_group;
use super::{RunPlanNow, RunPlanNowHandler};
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::GroupRunDto;
use crate::error::{AppError, ConflictKind};
use crate::ports::{PlanRepository, ServerGroupRepository, ServerRepository};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunServerGroupNow {
    pub group_id: String,
}

impl Command for RunServerGroupNow {
    type Output = GroupRunDto;
    const NAME: &'static str = "RunServerGroupNow";
    /// Like `RunPlanNow`: the executor must see each queued run at once.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerGroupId>(&self.group_id).map(drop)
    }
}

pub struct RunServerGroupNowHandler {
    groups: Arc<dyn ServerGroupRepository>,
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    /// The same handler the bus uses for `RunPlanNow` (it serialises the queueing).
    run_now: Arc<RunPlanNowHandler>,
}

impl RunServerGroupNowHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, run_now: Arc<RunPlanNowHandler>) -> Self {
        Self {
            groups: ctx.server_groups.clone(),
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            run_now,
        }
    }
}

#[async_trait]
impl CommandHandler<RunServerGroupNow> for RunServerGroupNowHandler {
    async fn handle(&self, cmd: RunServerGroupNow) -> Result<GroupRunDto, AppError> {
        let group = parse_id(&cmd.group_id)?;
        let plans = plans_of_group(&*self.groups, &*self.servers, &*self.plans, group).await?;
        let mut report = GroupRunDto::default();
        for plan in plans.iter().filter(|p| p.is_enabled()) {
            match self.run_now.handle(RunPlanNow::manual(plan.id())).await {
                Ok(run) => report.queued.push(run.to_string()),
                Err(AppError::Conflict(ConflictKind::AlreadyRunning)) => {
                    report.already_running += 1;
                }
                Err(AppError::Conflict(ConflictKind::ServerOffline)) => report.offline += 1,
                Err(e) => return Err(e),
            }
        }
        tracing::info!(group_id = %group, queued = report.queued.len(), "group run requested");
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::ServerHealth;
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access, sftp_access};

    #[test]
    fn queues_every_enabled_task_and_skips_the_running_ones() {
        let env = TestEnv::new();
        let prod = env.seed_group("Producción");
        let mut web = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        env.seed_membership(&mut web, Some(prod.id()));
        let mut crm = env.seed_server("crm-db", vec![mysql_access()]);
        env.seed_membership(&mut crm, Some(prod.id()));
        let outside = env.seed_server("nas", vec![mysql_access()]);
        let shop = env.seed_db_plan(&web, "shop");
        env.seed_files_plan(&web, "/var/www");
        let mut paused = env.seed_db_plan(&crm, "crm");
        paused.disable(env.clock.now()).unwrap();
        block_on(env.plans.save(&mut paused)).unwrap();
        env.seed_db_plan(&outside, "media");
        env.queue_run(&shop);

        let report = block_on(env.commands().dispatch(RunServerGroupNow {
            group_id: prod.id().to_string(),
        }))
        .unwrap();
        assert_eq!(report.queued.len(), 1, "only /var/www");
        assert_eq!(report.already_running, 1);
        assert_eq!(report.offline, 0);
        assert_eq!(env.executor.submitted().len(), 1);
    }

    #[test]
    fn offline_servers_are_reported() {
        let env = TestEnv::new();
        let prod = env.seed_group("Producción");
        let mut web = env.seed_server("web-01", vec![mysql_access()]);
        env.seed_membership(&mut web, Some(prod.id()));
        env.seed_db_plan(&web, "shop");
        env.set_server_health(web.id(), ServerHealth::Offline);
        let report = block_on(env.commands().dispatch(RunServerGroupNow {
            group_id: prod.id().to_string(),
        }))
        .unwrap();
        assert_eq!(report.offline, 1);
        assert!(report.queued.is_empty());
    }
}
