//! `DuplicatePlan`: a copy of a task (same resource, schedule, retention and options) under
//! a free name and in its own folder. The copy starts **disabled** so it never runs twice by
//! surprise; the user reviews it and enables it.

use std::sync::Arc;

use arka_domain::shared::PlanId;
use arka_domain::tasks::{BackupPlan, NewPlan, PlanName};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, ServerRepository};
use crate::support::{load_plan, load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DuplicatePlan {
    pub plan_id: String,
}

impl Command for DuplicatePlan {
    type Output = PlanId;
    const NAME: &'static str = "DuplicatePlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(drop)
    }
}

pub struct DuplicatePlanHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    clock: Arc<dyn Clock>,
}

impl DuplicatePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

/// `"shop (copia)"`, `"shop (copia 2)"`… the first one not in `taken`.
fn copy_name(original: &str, taken: &[String]) -> Result<PlanName, AppError> {
    let mut n = 1u32;
    loop {
        let candidate = if n == 1 {
            format!("{original} (copia)")
        } else {
            format!("{original} (copia {n})")
        };
        if !taken.iter().any(|t| t.eq_ignore_ascii_case(&candidate)) {
            return Ok(PlanName::new(&candidate)?);
        }
        n += 1;
    }
}

#[async_trait]
impl CommandHandler<DuplicatePlan> for DuplicatePlanHandler {
    async fn handle(&self, cmd: DuplicatePlan) -> Result<PlanId, AppError> {
        let original = load_plan(&*self.plans, parse_id(&cmd.plan_id)?).await?;
        let server = load_server(&*self.servers, original.server_id()).await?;
        let taken: Vec<String> = self
            .plans
            .list_by_server(server.id())
            .await?
            .iter()
            .map(|p| p.name().as_str().to_owned())
            .collect();
        let now = self.clock.now();
        let new = NewPlan {
            id: PlanId::new(),
            name: copy_name(original.name().as_str(), &taken)?,
            source: original.source().clone(),
            schedule: original.schedule().clone(),
            misfire: original.misfire_policy(),
            retention: *original.retention(),
            options: original.options().clone(),
        };
        let subdirs = self.plans.taken_subdirs().await?;
        let mut plan = BackupPlan::create(new, &server, &subdirs, now)?;
        plan.disable(now)?;
        self.plans.save(&mut plan).await?;
        tracing::info!(plan_id = %plan.id(), from = %original.id(), "plan duplicated");
        Ok(plan.id())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::create_plan::tests::db_plan;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn duplicates_disabled_with_a_free_name_and_folder() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let bus = env.commands();
        let id = block_on(bus.dispatch(db_plan(server.id(), "shop", "shop"))).unwrap();
        let copy = block_on(bus.dispatch(DuplicatePlan {
            plan_id: id.to_string(),
        }))
        .unwrap();
        let (a, b) = (env.plan(id), env.plan(copy));
        assert_eq!(b.name().as_str(), "shop (copia)");
        assert!(!b.is_enabled(), "the copy starts disabled");
        assert_eq!(a.source(), b.source());
        assert_eq!(a.schedule(), b.schedule());
        assert_eq!(a.retention(), b.retention());
        assert_ne!(a.repo_subdir(), b.repo_subdir());
        let again = block_on(bus.dispatch(DuplicatePlan {
            plan_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(env.plan(again).name().as_str(), "shop (copia 2)");
        let missing = block_on(bus.dispatch(DuplicatePlan {
            plan_id: PlanId::new().to_string(),
        }));
        assert_eq!(missing.unwrap_err().code(), "not_found");
    }
}
