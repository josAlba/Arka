//! `DisablePlan`: the plan stops being scheduled (manual runs still work).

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
pub struct DisablePlan {
    pub plan_id: String,
}

impl Command for DisablePlan {
    type Output = ();
    const NAME: &'static str = "DisablePlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(drop)
    }
}

pub struct DisablePlanHandler {
    plans: Arc<dyn PlanRepository>,
    clock: Arc<dyn Clock>,
}

impl DisablePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<DisablePlan> for DisablePlanHandler {
    async fn handle(&self, cmd: DisablePlan) -> Result<(), AppError> {
        let mut plan = load_plan(&*self.plans, parse_id(&cmd.plan_id)?).await?;
        plan.disable(self.clock.now())?;
        self.plans.save(&mut plan).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::EnablePlan;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn disable_and_enable_toggle_once() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let id = plan.id().to_string();
        block_on(env.commands().dispatch(DisablePlan {
            plan_id: id.clone(),
        }))
        .unwrap();
        block_on(env.commands().dispatch(DisablePlan {
            plan_id: id.clone(),
        }))
        .unwrap();
        assert!(!env.plan(plan.id()).is_enabled());
        assert_eq!(env.events_named("PlanDisabled"), 1, "idempotent");
        block_on(env.commands().dispatch(EnablePlan { plan_id: id })).unwrap();
        assert!(env.plan(plan.id()).is_enabled());
        assert_eq!(env.events_named("PlanEnabled"), 1);
    }

    #[test]
    fn unknown_plan_is_not_found() {
        let env = TestEnv::new();
        let err = block_on(env.commands().dispatch(DisablePlan {
            plan_id: PlanId::new().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
        let err = block_on(env.commands().dispatch(DisablePlan {
            plan_id: "nope".into(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
