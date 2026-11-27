//! `DeletePlan`: soft delete; its versions stay in the registry and on disk.

use std::sync::Arc;

use arka_domain::shared::PlanId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository};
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
    clock: Arc<dyn Clock>,
}

impl DeletePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<DeletePlan> for DeletePlanHandler {
    async fn handle(&self, cmd: DeletePlan) -> Result<(), AppError> {
        let mut plan = load_plan(&*self.plans, parse_id(&cmd.plan_id)?).await?;
        plan.delete(self.clock.now())?;
        self.plans.save(&mut plan).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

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
