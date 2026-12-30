//! `DeletePlan`: soft delete; its versions stay in the registry and on disk.

use std::sync::Arc;

use arka_domain::shared::PlanId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, VersionRepository};
use crate::support::{load_plan, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DeletePlan {
    pub plan_id: String,
}

impl Command for DeletePlan {
    type Output = ();
    const NAME: &'static str = "DeletePlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(drop)
    }
}

pub struct DeletePlanHandler {
    plans: Arc<dyn PlanRepository>,
    versions: Arc<dyn VersionRepository>,
    clock: Arc<dyn Clock>,
}

impl DeletePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            versions: ctx.versions.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<DeletePlan> for DeletePlanHandler {
    async fn handle(&self, cmd: DeletePlan) -> Result<(), AppError> {
        let mut plan = load_plan(&*self.plans, parse_id(&cmd.plan_id)?).await?;
        let plan_id = plan.id();
        let now = self.clock.now();
        plan.delete(now)?;
        self.plans.save(&mut plan).await?;
        // The synchronizer only walks live plans: a pending copy of a deleted one would
        // stay pending forever (and keep its "copies pending" alert). Close it with a
        // reason; the versions and their copies that are there are kept.
        for mut version in self.versions.list_by_plan(plan_id).await? {
            if version.status().is_deleted() {
                continue;
            }
            let pending: Vec<_> = version
                .copies()
                .iter()
                .filter(|c| c.state().is_pending())
                .map(|c| (c.destination(), c.role()))
                .collect();
            if pending.is_empty() {
                continue;
            }
            for (destination, role) in pending {
                version.copy_failed(
                    destination,
                    role,
                    arka_domain::catalog::PLAN_DELETED,
                    "La tarea se eliminó antes de entregar la copia",
                    now,
                )?;
            }
            self.versions.save(&mut version).await?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};
    use arka_domain::shared::DestinationId;
    use arka_domain::tasks::TargetRole;

    #[test]
    fn closes_the_pending_copies_of_its_versions() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let version = env.seed_version(&plan, env.clock.now(), 100);
        let usb = DestinationId::new();
        let mut v = env.version(version.id());
        v.copy_pending(usb, TargetRole::Copy, env.clock.now())
            .unwrap();
        v.pull_events();
        block_on(env.versions.save(&mut v)).unwrap();
        assert!(
            env.version(version.id())
                .copies()
                .iter()
                .any(|c| c.state().is_pending())
        );

        block_on(env.commands().dispatch(DeletePlan {
            plan_id: plan.id().to_string(),
        }))
        .unwrap();
        let after = env.version(version.id());
        assert!(
            after.copies().iter().all(|c| !c.state().is_pending()),
            "no copy of a deleted plan waits for the synchronizer"
        );
        assert!(after.copies().iter().any(|c| matches!(c.state(), arka_domain::catalog::CopyState::Failed { code, .. } if code == "PLAN_DELETED")));
    }

    #[test]
    fn soft_deletes_and_frees_the_server() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        block_on(env.commands().dispatch(DeletePlan {
            plan_id: plan.id().to_string(),
        }))
        .unwrap();
        assert!(env.plan(plan.id()).is_deleted());
        assert_eq!(env.events_named("PlanDeleted"), 1);
        // The server can now be removed.
        block_on(env.commands().dispatch(crate::commands::RemoveServer {
            server_id: server.id().to_string(),
        }))
        .unwrap();
        let err = block_on(env.commands().dispatch(DeletePlan {
            plan_id: plan.id().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
