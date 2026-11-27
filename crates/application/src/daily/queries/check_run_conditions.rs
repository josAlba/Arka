//! `CheckRunConditions`: may this task copy now? "Copiar ahora" asks before copying anyway
//! when a condition is not met (SDD §10.13).

use arka_domain::shared::PlanId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::conditions::ConditionGate;
use crate::daily::dto::RunConditionsCheckDto;
use crate::error::AppError;
use crate::ports::PlanRepository;
use crate::support::{load_plan, parse_id};
use std::sync::Arc;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CheckRunConditions {
    pub plan_id: String,
}

impl Query for CheckRunConditions {
    type Output = RunConditionsCheckDto;
    const NAME: &'static str = "CheckRunConditions";
}

pub struct CheckRunConditionsHandler {
    gate: ConditionGate,
    plans: Arc<dyn PlanRepository>,
}

impl CheckRunConditionsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            gate: ConditionGate::new(ctx.plans.clone(), daily.store.clone(), daily.power.clone()),
            plans: ctx.plans.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<CheckRunConditions> for CheckRunConditionsHandler {
    async fn handle(&self, q: CheckRunConditions) -> Result<RunConditionsCheckDto, AppError> {
        let id: PlanId = parse_id(&q.plan_id)?;
        let plan = load_plan(&*self.plans, id).await?;
        let (conditions, state, unmet) = self.gate.evaluate(id).await;
        Ok(RunConditionsCheckDto {
            met: unmet.is_none(),
            unmet: unmet.map(Into::into),
            conditions: (&conditions).into(),
            own: plan.options().conditions().is_some(),
            power: (&state).into(),
        })
    }
}
