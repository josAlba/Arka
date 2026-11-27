//! `EnablePlan`: the scheduler tracks the plan again.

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
pub struct EnablePlan {
    pub plan_id: String,
}

impl Command for EnablePlan {
    type Output = ();
    const NAME: &'static str = "EnablePlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(drop)
    }
}

pub struct EnablePlanHandler {
    plans: Arc<dyn PlanRepository>,
    clock: Arc<dyn Clock>,
}

impl EnablePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<EnablePlan> for EnablePlanHandler {
    async fn handle(&self, cmd: EnablePlan) -> Result<(), AppError> {
        let mut plan = load_plan(&*self.plans, parse_id(&cmd.plan_id)?).await?;
        plan.enable(self.clock.now())?;
        self.plans.save(&mut plan).await?;
        Ok(())
    }
}
