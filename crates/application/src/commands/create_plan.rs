//! `CreatePlan`: a backup task over one resource of a server.

use std::sync::Arc;

use arka_domain::shared::{PlanId, ServerId};
use arka_domain::tasks::{BackupPlan, NewPlan, PlanName};
use async_trait::async_trait;

use super::inputs::{MisfireInput, OptionsInput, RetentionInput, ScheduleInput, SourceInput};
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, ServerRepository, SettingsRepository};
use crate::support::{ensure_plan_name_free, load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CreatePlan {
    pub server_id: String,
    pub name: String,
    pub source: SourceInput,
    pub schedule: ScheduleInput,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub misfire: Option<MisfireInput>,
    pub retention: RetentionInput,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub options: Option<OptionsInput>,
    /// `false`: the task is created paused, atomically (the scheduler never sees it
    /// enabled). `None` = enabled.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub enabled: Option<bool>,
}

impl Command for CreatePlan {
    type Output = PlanId;
    const NAME: &'static str = "CreatePlan";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        PlanName::new(&self.name)?;
        self.source.parse()?;
        self.schedule.parse()?;
        self.retention.parse(std::num::NonZeroU32::MIN)?;
        self.options.clone().unwrap_or_default().parse().map(drop)
    }
}

pub struct CreatePlanHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    settings: Arc<dyn SettingsRepository>,
    clock: Arc<dyn Clock>,
}

impl CreatePlanHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            settings: ctx.settings.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<CreatePlan> for CreatePlanHandler {
    async fn handle(&self, cmd: CreatePlan) -> Result<PlanId, AppError> {
        let server_id: ServerId = parse_id(&cmd.server_id)?;
        let server = load_server(&*self.servers, server_id).await?;
        let name = PlanName::new(&cmd.name)?;
        ensure_plan_name_free(&*self.plans, server_id, &name, None).await?;
        let settings = self.settings.get().await?;
        let taken = self.plans.taken_subdirs().await?;
        let new = NewPlan {
            id: PlanId::new(),
            name,
            source: cmd.source.parse_on(server_id)?,
            schedule: cmd.schedule.parse()?,
            misfire: cmd.misfire.unwrap_or_default().into(),
            retention: cmd.retention.parse(settings.default_min_keep)?,
            options: cmd.options.unwrap_or_default().parse()?,
        };
        let now = self.clock.now();
        let mut plan = BackupPlan::create(new, &server, &taken, now)?;
        if cmd.enabled == Some(false) {
            // Same aggregate, same save: `PlanCreated` + `PlanDisabled` in one transaction.
            plan.disable(now)?;
        }
        self.plans.save(&mut plan).await?;
        tracing::info!(plan_id = %plan.id(), server_id = %server_id, "plan created");
        Ok(plan.id())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::num::NonZeroU32;

    use arka_domain::inventory::Access;
    use futures::executor::block_on;

    use super::*;
    use crate::dto::AccessKindDto;
    use crate::error::ConflictKind;
    use crate::testing::{TestEnv, mysql_access};

    pub(crate) fn db_plan(server: ServerId, name: &str, database: &str) -> CreatePlan {
        CreatePlan {
            server_id: server.to_string(),
            name: name.into(),
            source: SourceInput::Database {
                access: AccessKindDto::Mysql,
                database: database.into(),
                tables: None,
                exclude_data: vec![],
                container: None,
                file: None,
            },
            schedule: ScheduleInput::Cron {
                expr: "15 3 * * *".into(),
            },
            misfire: None,
            retention: RetentionInput {
                keep_last: Some(7),
                ..Default::default()
            },
            options: None,
            enabled: None,
        }
    }

    #[test]
    fn creates_plan_with_derived_folder_and_default_min_keep() {
        let env = TestEnv::new();
        env.set_default_min_keep(2);
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let id = block_on(
            env.commands()
                .dispatch(db_plan(server.id(), "shop (MySQL)", "shop")),
        )
        .unwrap();
        let plan = env.plan(id);
        assert_eq!(plan.repo_subdir().as_str(), "web-01/db-shop");
        assert_eq!(plan.retention().min_keep(), NonZeroU32::new(2).unwrap());
        assert!(plan.is_enabled());
        // Same resource again: another folder.
        let id2 = block_on(
            env.commands()
                .dispatch(db_plan(server.id(), "shop bis", "shop")),
        )
        .unwrap();
        assert_eq!(env.plan(id2).repo_subdir().as_str(), "web-01/db-shop-2");
    }

    #[test]
    fn name_is_unique_per_server() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let other = env.seed_server("web-02", vec![mysql_access()]);
        block_on(
            env.commands()
                .dispatch(db_plan(server.id(), "shop", "shop")),
        )
        .unwrap();
        let err =
            block_on(env.commands().dispatch(db_plan(server.id(), "shop", "crm"))).unwrap_err();
        assert_eq!(
            err,
            AppError::Conflict(ConflictKind::NameTaken("shop".into()))
        );
        block_on(env.commands().dispatch(db_plan(other.id(), "shop", "shop"))).unwrap();
    }

    #[test]
    fn source_access_must_exist_on_server() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![Access::local()]);
        let err = block_on(
            env.commands()
                .dispatch(db_plan(server.id(), "shop", "shop")),
        )
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessNotFound");
        let mut too_often = db_plan(server.id(), "x", "x");
        too_often.schedule = ScheduleInput::Cron {
            expr: "* * * * *".into(),
        };
        let err = block_on(env.commands().dispatch(too_often)).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.scheduleTooFrequent");
    }

    #[test]
    fn a_plan_can_be_created_paused() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let id = block_on(env.commands().dispatch(CreatePlan {
            enabled: Some(false),
            ..db_plan(server.id(), "shop (MySQL)", "shop")
        }))
        .unwrap();
        assert!(!env.plan(id).is_enabled());
        assert_eq!(env.events_named("PlanCreated"), 1);
        assert_eq!(env.events_named("PlanDisabled"), 1);
    }
}
