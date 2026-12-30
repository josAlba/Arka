//! `CancelRun`: asks the executor to cancel a run. Its pipeline goes through
//! `Cancelling → Cleanup → Cancelled`. Runs the executor does not know (still `Queued` in the
//! store, or left active by a crash) are closed here.

use std::sync::Arc;

use arka_domain::execution::RunState;
use arka_domain::shared::RunId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, RunExecutor, RunRepository, StagingArea};
use crate::support::{load_run, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CancelRun {
    pub run_id: String,
}

impl Command for CancelRun {
    type Output = ();
    const NAME: &'static str = "CancelRun";
    /// It must not hold a write transaction while the pipeline saves the run.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<RunId>(&self.run_id).map(drop)
    }
}

pub struct CancelRunHandler {
    runs: Arc<dyn RunRepository>,
    executor: Arc<dyn RunExecutor>,
    staging: Arc<dyn StagingArea>,
    clock: Arc<dyn Clock>,
}

impl CancelRunHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            runs: ctx.runs.clone(),
            executor: ctx.executor.clone(),
            staging: ctx.staging.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<CancelRun> for CancelRunHandler {
    async fn handle(&self, cmd: CancelRun) -> Result<(), AppError> {
        let id: RunId = parse_id(&cmd.run_id)?;
        let run = load_run(&*self.runs, id).await?;
        if !run.state().is_terminal() && self.executor.cancel(id) {
            tracing::info!(run_id = %id, "cancellation requested");
            return Ok(());
        }
        // The executor may have finished the run between the load and `cancel` (it forgets a
        // run only after its last save): decide on the current state, never a stale copy.
        let mut run = load_run(&*self.runs, id).await?;
        // It finished between both reads: there is nothing to cancel.
        if run.state().is_terminal() {
            return Ok(());
        }
        let now = self.clock.now();
        match run.state() {
            RunState::Running | RunState::Retrying => {
                // Orphan of a crash: nothing executes it anymore.
                run.cancel(now)?;
                self.cleanup_orphan(&mut run).await?;
            }
            RunState::Cancelling => self.cleanup_orphan(&mut run).await?,
            // Queued → Cancelled; terminal states → InvalidTransition.
            _ => run.cancel(now)?,
        }
        self.runs.save(&mut run).await?;
        Ok(())
    }
}

impl CancelRunHandler {
    async fn cleanup_orphan(
        &self,
        run: &mut arka_domain::execution::BackupRun,
    ) -> Result<(), AppError> {
        if let Err(e) = self.staging.cleanup(run.id()).await {
            tracing::warn!(run_id = %run.id(), error = %e, "could not clean the staging of an orphan run");
        }
        run.cleanup_done(self.clock.now())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::commands::RunPlanNow;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn known_runs_are_cancelled_by_the_executor() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let id = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap();
        block_on(env.commands().dispatch(CancelRun {
            run_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(env.executor.cancelled(), vec![id]);
        assert_eq!(
            env.run(id).state(),
            RunState::Queued,
            "the pipeline finishes it"
        );
    }

    #[test]
    fn unknown_queued_run_is_cancelled_here() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let id = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap();
        env.executor.forget_all();
        block_on(env.commands().dispatch(CancelRun {
            run_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(env.run(id).state(), RunState::Cancelled);
        // Cancelling it again is a no-op.
        block_on(env.commands().dispatch(CancelRun {
            run_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(env.run(id).state(), RunState::Cancelled);
    }

    #[test]
    fn orphan_running_run_is_closed_and_cleaned() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let id = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap();
        let mut run = env.run(id);
        run.start(env.clock.now()).unwrap();
        block_on(crate::ports::RunRepository::save(&*env.runs, &mut run)).unwrap();
        env.store.put_staging(id, "shop.sql", b"--");
        env.executor.forget_all();
        block_on(env.commands().dispatch(CancelRun {
            run_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(env.run(id).state(), RunState::Cancelled);
        assert!(env.store.staging_is_empty());
    }

    /// The run is loaded while still `Running`, then the pipeline finishes it and the
    /// executor forgets it before `cancel` is asked: the finished run must not be rewritten.
    #[test]
    fn a_run_that_finishes_during_the_cancel_request_is_left_alone() {
        use std::sync::{Arc, Mutex};

        use arka_domain::execution::BackupRun;
        use arka_domain::shared::PlanId;
        use async_trait::async_trait;

        use crate::ports::RepoError;

        /// Returns a stale copy on the first `get` (the race window).
        struct StaleOnce {
            inner: Arc<dyn RunRepository>,
            stale: Mutex<Option<BackupRun>>,
        }

        #[async_trait]
        impl RunRepository for StaleOnce {
            async fn get(&self, id: RunId) -> Result<Option<BackupRun>, RepoError> {
                if let Some(run) = self.stale.lock().unwrap().take() {
                    return Ok(Some(run));
                }
                self.inner.get(id).await
            }
            async fn find_active_by_plan(
                &self,
                plan: PlanId,
            ) -> Result<Option<BackupRun>, RepoError> {
                self.inner.find_active_by_plan(plan).await
            }
            async fn list_active(&self) -> Result<Vec<BackupRun>, RepoError> {
                self.inner.list_active().await
            }
            async fn save(&self, run: &mut BackupRun) -> Result<(), RepoError> {
                self.inner.save(run).await
            }
        }

        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        env.secrets.insert("arka/web-01/mysql", "pw");
        let plan = env.seed_db_plan(&server, "shop");
        let id = env.queue_run(&plan);
        let mut stale = env.run(id);
        stale.start(env.clock.now()).unwrap();
        let outcome = block_on(
            env.pipeline()
                .execute(id, tokio_util::sync::CancellationToken::new()),
        )
        .unwrap();
        assert!(matches!(
            outcome,
            crate::execution::RunOutcome::Succeeded { .. }
        ));
        let version = env.run(id).produced_version();
        let mut ctx = env.ctx.clone();
        ctx.runs = Arc::new(StaleOnce {
            inner: env.runs.clone(),
            stale: Mutex::new(Some(stale)),
        });
        let handler = CancelRunHandler::new(&ctx);
        let result = block_on(crate::bus::CommandHandler::handle(
            &handler,
            CancelRun {
                run_id: id.to_string(),
            },
        ));
        assert!(
            result.is_ok(),
            "cancelling a run that just finished is a no-op"
        );
        let run = env.run(id);
        assert_eq!(run.state(), RunState::Succeeded);
        assert_eq!(run.produced_version(), version);
    }
}
