//! `EnableServerGroupPlans` / `DisableServerGroupPlans`: the "Activar / Desactivar" switch of
//! a group header. Every live task of its servers, in one transaction.

use std::sync::Arc;

use arka_domain::shared::ServerGroupId;
use async_trait::async_trait;

use super::group_plans::plans_of_group;
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, ServerGroupRepository, ServerRepository};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct EnableServerGroupPlans {
    pub group_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DisableServerGroupPlans {
    pub group_id: String,
}

impl Command for EnableServerGroupPlans {
    type Output = ();
    const NAME: &'static str = "EnableServerGroupPlans";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerGroupId>(&self.group_id).map(drop)
    }
}

impl Command for DisableServerGroupPlans {
    type Output = ();
    const NAME: &'static str = "DisableServerGroupPlans";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerGroupId>(&self.group_id).map(drop)
    }
}

/// Handles both commands.
pub struct SetServerGroupPlansHandler {
    groups: Arc<dyn ServerGroupRepository>,
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    clock: Arc<dyn Clock>,
}

impl SetServerGroupPlansHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            groups: ctx.server_groups.clone(),
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            clock: ctx.clock.clone(),
        }
    }

    async fn set(&self, group_id: &str, enabled: bool) -> Result<(), AppError> {
        let group = parse_id(group_id)?;
        let plans = plans_of_group(&*self.groups, &*self.servers, &*self.plans, group).await?;
        let now = self.clock.now();
        for mut plan in plans.into_iter().filter(|p| p.is_enabled() != enabled) {
            if enabled {
                plan.enable(now)?;
            } else {
                plan.disable(now)?;
            }
            self.plans.save(&mut plan).await?;
        }
        Ok(())
    }
}

#[async_trait]
impl CommandHandler<EnableServerGroupPlans> for SetServerGroupPlansHandler {
    async fn handle(&self, cmd: EnableServerGroupPlans) -> Result<(), AppError> {
        self.set(&cmd.group_id, true).await
    }
}

#[async_trait]
impl CommandHandler<DisableServerGroupPlans> for SetServerGroupPlansHandler {
    async fn handle(&self, cmd: DisableServerGroupPlans) -> Result<(), AppError> {
        self.set(&cmd.group_id, false).await
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access, sftp_access};

    #[test]
    fn toggles_every_task_of_the_group_only() {
        let env = TestEnv::new();
        let prod = env.seed_group("Producción");
        let mut web = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        env.seed_membership(&mut web, Some(prod.id()));
        let outside = env.seed_server("nas", vec![mysql_access()]);
        let shop = env.seed_db_plan(&web, "shop");
        let www = env.seed_files_plan(&web, "/var/www");
        let media = env.seed_db_plan(&outside, "media");
        let group_id = prod.id().to_string();

        block_on(env.commands().dispatch(DisableServerGroupPlans {
            group_id: group_id.clone(),
        }))
        .unwrap();
        assert!(!env.plan(shop.id()).is_enabled());
        assert!(!env.plan(www.id()).is_enabled());
        assert!(
            env.plan(media.id()).is_enabled(),
            "other groups are untouched"
        );
        assert_eq!(env.events_named("PlanDisabled"), 2);

        block_on(env.commands().dispatch(EnableServerGroupPlans { group_id })).unwrap();
        assert!(env.plan(shop.id()).is_enabled());
        assert_eq!(env.events_named("PlanEnabled"), 2);
    }
}
