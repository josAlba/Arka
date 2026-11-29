//! `SetPlanDrill`: the cadence and the test server of one task (inherit, its own or off).
//! The test server is never the server of the task. Recorded in the configuration audit.

use std::sync::Arc;

use arka_domain::drill::{TestServerChoice, check_test_server};
use arka_domain::inventory::AccessKind;
use arka_domain::shared::PlanId;
use arka_domain::tasks::{Source, SourceKind};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::drill::DrillContext;
use crate::drill::convert::{cadence_of, engines, test_server_of};
use crate::drill::dto::{PlanCadenceDto, TestServerChoiceDto};
use crate::drill::ports::PlanDrillSettings;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, ServerRepository};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetPlanDrill {
    pub plan_id: String,
    pub cadence: PlanCadenceDto,
    pub test_server: TestServerChoiceDto,
}

impl Command for SetPlanDrill {
    type Output = ();
    const NAME: &'static str = "SetPlanDrill";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id)?;
        cadence_of(self.cadence)?;
        test_server_of(&self.test_server)?;
        Ok(())
    }
}

pub struct SetPlanDrillHandler {
    plans: Arc<dyn PlanRepository>,
    servers: Arc<dyn ServerRepository>,
    clock: Arc<dyn Clock>,
    drill: DrillContext,
}

impl SetPlanDrillHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, drill: &DrillContext) -> Self {
        Self {
            plans: ctx.plans.clone(),
            servers: ctx.servers.clone(),
            clock: ctx.clock.clone(),
            drill: drill.clone(),
        }
    }
}

fn invalid(reason: &str) -> AppError {
    AppError::Validation(arka_domain::DomainError::InvalidValue {
        field: "test_server",
        reason: reason.into(),
    })
}

#[async_trait]
impl CommandHandler<SetPlanDrill> for SetPlanDrillHandler {
    async fn handle(&self, cmd: SetPlanDrill) -> Result<(), AppError> {
        let plan_id: PlanId = parse_id(&cmd.plan_id)?;
        let plan = self
            .plans
            .get(plan_id)
            .await?
            .filter(|p| !p.is_deleted())
            .ok_or_else(|| AppError::not_found("plan", plan_id))?;
        let settings = PlanDrillSettings {
            cadence: cadence_of(cmd.cadence)?,
            test_server: test_server_of(&cmd.test_server)?,
        };
        if let TestServerChoice::Server(id) = settings.test_server {
            if plan.source().kind() != SourceKind::Database {
                return Err(invalid("only database tasks are restored on a test server"));
            }
            check_test_server(id, plan.server_id())?;
            let server = self
                .servers
                .get(id)
                .await?
                .ok_or_else(|| AppError::not_found("server", id))?;
            let needed = match plan.source() {
                Source::Database { access, .. }
                    if matches!(access, AccessKind::MySql | AccessKind::Postgres) =>
                {
                    Some(*access)
                }
                _ => None,
            };
            let fits = match needed {
                Some(kind) => server.access(kind).is_some(),
                None => !engines(&server).is_empty(),
            };
            if !fits {
                return Err(invalid(
                    "the test server needs an access of the engine of the task",
                ));
            }
        }
        let before = self
            .drill
            .store
            .plans()
            .await?
            .get(&plan_id)
            .copied()
            .unwrap_or_default();
        if before == settings {
            return Ok(());
        }
        self.drill.store.save_plan(plan_id, &settings).await?;
        if let Err(e) = self
            .drill
            .activity
            .record(
                self.clock.now(),
                ActivityCategory::Config,
                ActivityLevel::Info,
                "drill.plan_changed",
                format!(
                    "Prueba de restauración de la tarea {} cambiada",
                    plan.name()
                ),
            )
            .await
        {
            tracing::warn!(error = %e, "activity entry not recorded");
        }
        Ok(())
    }
}
