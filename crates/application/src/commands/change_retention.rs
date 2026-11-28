//! `ChangeRetention`: a new retention policy for a plan (audited with old and new values).

use std::sync::Arc;

use arka_domain::shared::PlanId;
use async_trait::async_trait;

use super::inputs::RetentionInput;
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
pub struct ChangeRetention {
    pub plan_id: String,
    /// `min_keep: None` keeps the plan's current value.
    pub retention: RetentionInput,
}

impl Command for ChangeRetention {
    type Output = ();
    const NAME: &'static str = "ChangeRetention";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id)?;
        self.retention.parse(std::num::NonZeroU32::MIN).map(drop)
    }
}

pub struct ChangeRetentionHandler {
    plans: Arc<dyn PlanRepository>,
    clock: Arc<dyn Clock>,
}

impl ChangeRetentionHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ChangeRetention> for ChangeRetentionHandler {
    async fn handle(&self, cmd: ChangeRetention) -> Result<(), AppError> {
        let id: PlanId = parse_id(&cmd.plan_id)?;
        let mut plan = load_plan(&*self.plans, id).await?;
        let policy = cmd.retention.parse(plan.retention().min_keep())?;
        plan.change_retention(policy, self.clock.now())?;
        self.plans.save(&mut plan).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::tasks::RetentionPolicy;
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn changes_policy_and_emits_event() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let cmd = ChangeRetention {
            plan_id: plan.id().to_string(),
            retention: RetentionInput {
                keep_last: Some(3),
                ..Default::default()
            },
        };
        block_on(env.commands().dispatch(cmd)).unwrap();
        let expected = RetentionPolicy::keep_last_n(std::num::NonZeroU32::new(3).unwrap());
        assert_eq!(*env.plan(plan.id()).retention(), expected);
        assert_eq!(env.events_named("RetentionChanged"), 1);
    }

    #[test]
    fn invalid_policy_is_rejected() {
        let env = TestEnv::new();
        let cmd = ChangeRetention {
            plan_id: PlanId::new().to_string(),
            retention: RetentionInput {
                max_total_bytes: Some(0),
                ..Default::default()
            },
        };
        let err = block_on(env.commands().dispatch(cmd)).unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
