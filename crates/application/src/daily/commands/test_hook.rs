//! `TestHook`: "Probar" in the scripts editor runs the script once on the server, with
//! sample values for its variables (`{run_id}` = `test`, `{outcome}` = `succeeded`).

use std::sync::Arc;

use arka_domain::shared::ServerId;
use arka_domain::tasks::{HookOutcome, HookStage, HookVariables};
use async_trait::async_trait;
use tokio_util::sync::CancellationToken;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::dto::{HookInput, HookStageDto, HookTestDto};
use crate::daily::hooks::HookRunner;
use crate::error::AppError;
use crate::ports::ServerRepository;
use crate::support::{load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TestHook {
    pub server_id: String,
    pub stage: HookStageDto,
    pub hook: HookInput,
    /// `{plan}` (the name typed in the wizard).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub plan_name: Option<String>,
}

impl Command for TestHook {
    type Output = HookTestDto;
    const NAME: &'static str = "TestHook";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        self.hook.parse(self.stage.into()).map(drop)
    }
}

pub struct TestHookHandler {
    runner: HookRunner,
    servers: Arc<dyn ServerRepository>,
}

impl TestHookHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            runner: daily.hooks.clone(),
            servers: ctx.servers.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<TestHook> for TestHookHandler {
    async fn handle(&self, cmd: TestHook) -> Result<HookTestDto, AppError> {
        let stage: HookStage = cmd.stage.into();
        let hook = cmd.hook.parse(stage)?;
        let server = load_server(&*self.servers, parse_id(&cmd.server_id)?).await?;
        let vars = HookVariables {
            plan: cmd.plan_name.unwrap_or_else(|| "prueba".to_owned()),
            server: server.name().as_str().to_owned(),
            run_id: "test".to_owned(),
            outcome: (stage == HookStage::After).then_some(HookOutcome::Succeeded),
        };
        let run = self
            .runner
            .run(server.id(), &hook, &vars, CancellationToken::new())
            .await;
        Ok(HookTestDto {
            ok: run.succeeded(),
            exit_code: run.exit_code,
            output: run.output,
            truncated: run.truncated,
            timed_out: run.timed_out,
            duration_ms: u64::try_from(run.duration.as_millis()).unwrap_or(u64::MAX),
            error: run.error,
        })
    }
}
