//! `GetPlan`: the stored definition of a task (source, schedule, retention, options), as the
//! edit form needs it. Read from the aggregate: the read models only keep labels.

use std::sync::Arc;

use arka_domain::shared::PlanId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::commands::inputs::{
    MisfireInput, OptionsInput, RetentionInput, ScheduleInput, SourceInput, TargetInput,
};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::PlanRepository;
use crate::support::{load_plan, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetPlan {
    pub plan_id: String,
}

/// Output of `GetPlan`: the same shapes `CreatePlan` / `UpdatePlan` take.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PlanDefinitionDto {
    pub id: String,
    pub name: String,
    pub server_id: String,
    pub source: SourceInput,
    pub schedule: ScheduleInput,
    pub misfire: MisfireInput,
    pub retention: RetentionInput,
    pub options: OptionsInput,
    /// The destinations (primary first) with their retention (SDD §6.3).
    pub targets: Vec<TargetInput>,
    pub enabled: bool,
    /// Folder of its versions, relative to the repository root.
    pub repo_subdir: String,
}

impl Query for GetPlan {
    type Output = PlanDefinitionDto;
    const NAME: &'static str = "GetPlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(drop)
    }
}

pub struct GetPlanHandler {
    plans: Arc<dyn PlanRepository>,
}

impl GetPlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetPlan> for GetPlanHandler {
    async fn handle(&self, query: GetPlan) -> Result<PlanDefinitionDto, AppError> {
        let plan = load_plan(&*self.plans, parse_id(&query.plan_id)?).await?;
        Ok(plan_definition(&plan))
    }
}

/// The editable definition of a plan (`GetPlan`, `ListPlans`).
pub(crate) fn plan_definition(plan: &arka_domain::tasks::BackupPlan) -> PlanDefinitionDto {
    PlanDefinitionDto {
        id: plan.id().to_string(),
        name: plan.name().as_str().to_owned(),
        server_id: plan.server_id().to_string(),
        source: plan.source().into(),
        schedule: plan.schedule().into(),
        misfire: plan.misfire_policy().into(),
        retention: plan.retention().into(),
        options: plan.options().into(),
        targets: plan.targets().iter().map(TargetInput::from).collect(),
        enabled: plan.is_enabled(),
        repo_subdir: plan.repo_subdir().as_str().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::create_plan::tests::db_plan;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn returns_what_create_plan_stored() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let create = db_plan(server.id(), "shop", "shop");
        let id = block_on(env.commands().dispatch(create.clone())).unwrap();
        let dto = block_on(env.queries().ask(GetPlan {
            plan_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(dto.name, "shop");
        assert_eq!(dto.source, create.source);
        assert_eq!(dto.schedule, create.schedule);
        assert_eq!(dto.retention.keep_last, Some(7));
        assert!(dto.enabled);
        assert_eq!(dto.repo_subdir, "web-01/db-shop");
    }
}
