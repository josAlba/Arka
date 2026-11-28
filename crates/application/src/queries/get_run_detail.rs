//! `GetRunDetail`: one run with its phases (Gantt), read from `runs` + `run_phases`.

use std::sync::Arc;

use arka_domain::shared::RunId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{RunDetailDto, RunLogLineDto};
use crate::error::AppError;
use crate::ports::{RunLogReader, RunRepository, VersionRepository};
use crate::support::{load_run, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetRunDetail {
    pub run_id: String,
}

impl Query for GetRunDetail {
    type Output = RunDetailDto;
    const NAME: &'static str = "GetRunDetail";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<RunId>(&self.run_id).map(drop)
    }
}

pub struct GetRunDetailHandler {
    runs: Arc<dyn RunRepository>,
    versions: Arc<dyn VersionRepository>,
    logs: Arc<dyn RunLogReader>,
}

impl GetRunDetailHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            runs: ctx.runs.clone(),
            versions: ctx.versions.clone(),
            logs: ctx.run_logs.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetRunDetail> for GetRunDetailHandler {
    async fn handle(&self, query: GetRunDetail) -> Result<RunDetailDto, AppError> {
        let run = load_run(&*self.runs, parse_id(&query.run_id)?).await?;
        let mut dto = RunDetailDto::from(&run);
        if let Some(version) = run.produced_version() {
            dto.version_file = self
                .versions
                .get(version)
                .await?
                .map(|v| v.file().as_str().to_owned());
        }
        dto.log_path = self.logs.location(run.id());
        // A missing or unreadable log does not hide the rest of the detail.
        dto.log = match self.logs.read(run.id()).await {
            Ok(lines) => lines.iter().map(RunLogLineDto::from).collect(),
            Err(e) => {
                tracing::warn!(run_id = %run.id(), error = %e, "run log not readable");
                Vec::new()
            }
        };
        Ok(dto)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::execution::RunPhase;
    use arka_domain::shared::ByteSize;
    use futures::executor::block_on;

    use super::*;
    use crate::commands::RunPlanNow;
    use crate::dto::{RunPhaseDto, RunStateDto};
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn maps_run_and_phases() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let id = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap();
        let mut run = env.run(id);
        let now = env.clock.now();
        run.start(now).unwrap();
        run.begin_phase(RunPhase::Preparing, now).unwrap();
        run.complete_phase(RunPhase::Preparing, ByteSize::new(10), 2, now)
            .unwrap();
        block_on(RunRepository::save(&*env.runs, &mut run)).unwrap();
        let dto = block_on(env.queries().ask(GetRunDetail {
            run_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(dto.state, RunStateDto::Running);
        assert_eq!(dto.plan_name, "shop");
        assert_eq!(dto.phases.len(), 1);
        assert_eq!(dto.phases[0].phase, RunPhaseDto::Preparing);
        assert_eq!(dto.phases[0].outcome.as_deref(), Some("completed"));
        assert_eq!(dto.version_file, None);
        assert!(dto.log_path.ends_with(&format!("runs/{id}.log")));
        assert!(dto.log.is_empty());
        env.run_logs.push(
            id,
            crate::ports::RunLogLine {
                at: now,
                level: crate::ports::RunLogLevel::Warn,
                message: "Preparación: inicio".into(),
            },
        );
        let dto = block_on(env.queries().ask(GetRunDetail {
            run_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(dto.log.len(), 1);
        assert_eq!(dto.log[0].level, crate::dto::LogLevelDto::Warn);
        let err = block_on(env.queries().ask(GetRunDetail {
            run_id: RunId::new().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
