//! `ChangePlanTargets` (SDD §6.3, RF-39): the primary destination and the copies of a plan,
//! each with its retention. The destinations must exist and the source volume of the plan
//! cannot be one of them. Versions already made keep their copies; the next runs deliver to
//! the new destinations.

use arka_domain::shared::PlanId;
use arka_domain::tasks::check_targets;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::commands::inputs::{TargetInput, parse_targets};
use crate::error::AppError;
use crate::ports::SettingsRepository;
use crate::storage::StorageContext;
use crate::support::{load_plan, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ChangePlanTargets {
    pub plan_id: String,
    pub targets: Vec<TargetInput>,
}

impl Command for ChangePlanTargets {
    type Output = ();
    const NAME: &'static str = "ChangePlanTargets";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id)?;
        parse_targets(&self.targets, std::num::NonZeroU32::MIN).map(drop)
    }
}

pub struct ChangePlanTargetsHandler {
    ctx: StorageContext,
    settings: std::sync::Arc<dyn SettingsRepository>,
}

impl ChangePlanTargetsHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext, settings: std::sync::Arc<dyn SettingsRepository>) -> Self {
        Self {
            ctx: ctx.clone(),
            settings,
        }
    }
}

#[async_trait]
impl CommandHandler<ChangePlanTargets> for ChangePlanTargetsHandler {
    async fn handle(&self, cmd: ChangePlanTargets) -> Result<(), AppError> {
        let mut plan = load_plan(&*self.ctx.plans, parse_id(&cmd.plan_id)?).await?;
        let min_keep = self.settings.get().await?.default_min_keep;
        let targets = parse_targets(&cmd.targets, min_keep)?;
        let destinations = self.ctx.destinations.list().await?;
        check_targets(&targets, plan.source(), &destinations)?;
        plan.change_targets(targets, self.ctx.clock.now())?;
        self.ctx.plans.save(&mut plan).await?;
        Ok(())
    }
}
