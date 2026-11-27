//! `RunPlanNow`: queues a run with a snapshot of the plan and submits it to the executor.
//! Used by the UI ("Copiar ahora") and by the scheduler (`RunPlanNow::scheduled`).
//!
//! - Disabled plan → `plan_disabled` (nothing is recorded).
//! - Manual run on a server the health probe reports offline → `server_offline`.
//! - The plan already has an active run → a `Skipped` run is recorded (registry/activity);
//!   the scheduler gets its id, a manual request gets `already_running`.

use std::sync::Arc;

use arka_domain::execution::{BackupRun, PlanSnapshot, RunTrigger, SkipReason};
use arka_domain::shared::{PlanId, RunId};
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use arka_domain::inventory::ServerHealth;

use crate::error::{AppError, ConflictKind};
use crate::ports::{Clock, PlanRepository, RunExecutor, RunRepository, ServerRepository};
use crate::support::{load_plan, load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunPlanNow {
    pub plan_id: String,
    /// `None` = manual. Not exposed over IPC: only the scheduler sets it.
    #[cfg_attr(feature = "ipc", serde(skip))]
    pub trigger: Option<RunTrigger>,
}

impl RunPlanNow {
    pub fn manual(plan: PlanId) -> Self {
        Self {
            plan_id: plan.to_string(),
            trigger: None,
        }
    }

    pub fn scheduled(plan: PlanId, fire_time: DateTime<Utc>) -> Self {
        Self {
            plan_id: plan.to_string(),
            trigger: Some(RunTrigger::Scheduled { fire_time }),
        }
    }
}

impl Command for RunPlanNow {
    type Output = RunId;
    const NAME: &'static str = "RunPlanNow";
    /// The executor must see the queued run as soon as it is submitted.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<PlanId>(&self.plan_id).map(drop)
    }
}

pub struct RunPlanNowHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    runs: Arc<dyn RunRepository>,
    executor: Arc<dyn RunExecutor>,
    clock: Arc<dyn Clock>,
    /// Serialises "is there an active run?" + "queue a new one": the command is not
    /// transactional, so two requests (scheduler fire + manual click) could both pass the
    /// check and execute the plan twice.
    queueing: futures::lock::Mutex<()>,
}

impl RunPlanNowHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            runs: ctx.runs.clone(),
            executor: ctx.executor.clone(),
            clock: ctx.clock.clone(),
            queueing: futures::lock::Mutex::new(()),
        }
    }
}

#[async_trait]
impl CommandHandler<RunPlanNow> for RunPlanNowHandler {
    async fn handle(&self, cmd: RunPlanNow) -> Result<RunId, AppError> {
        let plan_id: PlanId = parse_id(&cmd.plan_id)?;
        let plan = load_plan(&*self.plans, plan_id).await?;
        if !plan.is_enabled() {
            return Err(AppError::Conflict(ConflictKind::PlanDisabled));
        }
        let server = load_server(&*self.servers, plan.server_id()).await?;
        let manual = cmd.trigger.is_none_or(|t| t == RunTrigger::Manual);
        if manual && server.health() == ServerHealth::Offline {
            return Err(AppError::Conflict(ConflictKind::ServerOffline));
        }
        let snapshot = PlanSnapshot::capture(&plan, &server)?;
        let _queueing = self.queueing.lock().await;
        let now = self.clock.now();
        let id = RunId::new();
        let mut run =
            BackupRun::queue(id, snapshot, cmd.trigger.unwrap_or(RunTrigger::Manual), now);
        if self.runs.find_active_by_plan(plan_id).await?.is_some() {
            run.skip(SkipReason::AlreadyRunning, now)?;
            self.runs.save(&mut run).await?;
            tracing::info!(run_id = %id, plan_id = %plan_id, "run skipped: already running");
            return if manual {
                Err(AppError::Conflict(ConflictKind::AlreadyRunning))
            } else {
                Ok(id)
            };
        }
        self.runs.save(&mut run).await?;
        if let Err(e) = self.executor.submit(id) {
            tracing::error!(run_id = %id, error = %e, "executor rejected the run");
            run.cancel(self.clock.now())?;
            self.runs.save(&mut run).await?;
            return Err(e);
        }
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::execution::RunState;
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn queues_a_run_with_snapshot_and_submits_it() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let id = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap();
        let run = env.run(id);
        assert_eq!(run.state(), RunState::Queued);
        assert_eq!(run.plan().plan_id(), plan.id());
        assert_eq!(run.trigger(), RunTrigger::Manual);
        assert_eq!(env.executor.submitted(), vec![id]);
    }

    #[test]
    fn second_run_while_one_is_active_is_skipped() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let first = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap();
        let fire = env.clock.now();
        let second = block_on(
            env.commands()
                .dispatch(RunPlanNow::scheduled(plan.id(), fire)),
        )
        .unwrap();
        assert_ne!(first, second);
        let skipped = env.run(second);
        assert_eq!(skipped.state(), RunState::Skipped);
        assert_eq!(skipped.trigger(), RunTrigger::Scheduled { fire_time: fire });
        let err = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap_err();
        assert_eq!(err.code(), "already_running");
        assert_eq!(env.runs.all().len(), 3, "the manual skip is recorded too");
        assert_eq!(
            env.executor.submitted(),
            vec![first],
            "skipped runs are not submitted"
        );
    }

    #[test]
    fn disabled_plan_and_offline_server_are_refused() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        env.set_server_health(server.id(), arka_domain::inventory::ServerHealth::Offline);
        let err = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap_err();
        assert_eq!(err.code(), "server_offline");
        // The scheduler still tries (the run will fail or recover on its own).
        block_on(
            env.commands()
                .dispatch(RunPlanNow::scheduled(plan.id(), env.clock.now())),
        )
        .unwrap();
        let other = env.seed_db_plan(&server, "crm");
        block_on(env.commands().dispatch(crate::commands::DisablePlan {
            plan_id: other.id().to_string(),
        }))
        .unwrap();
        let err = block_on(env.commands().dispatch(RunPlanNow::manual(other.id()))).unwrap_err();
        assert_eq!(err.code(), "plan_disabled");
    }

    #[test]
    fn executor_failure_cancels_the_queued_run() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        env.executor.reject_submissions();
        let err = block_on(env.commands().dispatch(RunPlanNow::manual(plan.id()))).unwrap_err();
        assert_eq!(err.code(), "unavailable");
        let runs = env.runs.all();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].state(), RunState::Cancelled);
    }

    #[test]
    fn unknown_plan_is_not_found() {
        let env = TestEnv::new();
        let err = block_on(env.commands().dispatch(RunPlanNow::manual(PlanId::new()))).unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    /// Scheduler fire and "Copiar ahora" at the same time: the check for an active run and
    /// the insert of the new one must not interleave (only one run may become active).
    #[test]
    fn concurrent_requests_queue_a_single_active_run() {
        use std::sync::Arc;

        use arka_domain::execution::BackupRun;
        use futures::future::join;

        use crate::ports::RepoError;

        /// Yields to the executor before answering (a real database round trip).
        struct Slow(Arc<dyn RunRepository>);

        async fn yield_now() {
            let mut yielded = false;
            futures::future::poll_fn(|cx| {
                if yielded {
                    std::task::Poll::Ready(())
                } else {
                    yielded = true;
                    cx.waker().wake_by_ref();
                    std::task::Poll::Pending
                }
            })
            .await;
        }

        #[async_trait]
        impl RunRepository for Slow {
            async fn get(&self, id: RunId) -> Result<Option<BackupRun>, RepoError> {
                self.0.get(id).await
            }
            async fn find_active_by_plan(
                &self,
                plan: PlanId,
            ) -> Result<Option<BackupRun>, RepoError> {
                let found = self.0.find_active_by_plan(plan).await;
                yield_now().await;
                found
            }
            async fn list_active(&self) -> Result<Vec<BackupRun>, RepoError> {
                self.0.list_active().await
            }
            async fn save(&self, run: &mut BackupRun) -> Result<(), RepoError> {
                yield_now().await;
                self.0.save(run).await
            }
        }

        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let plan = env.seed_db_plan(&server, "shop");
        let mut ctx = env.ctx.clone();
        ctx.runs = Arc::new(Slow(env.runs.clone()));
        let handler = RunPlanNowHandler::new(&ctx);
        let fire = env.clock.now();
        let (a, b) = block_on(join(
            handler.handle(RunPlanNow::scheduled(plan.id(), fire)),
            handler.handle(RunPlanNow::manual(plan.id())),
        ));
        assert!(a.is_ok());
        assert_eq!(b.unwrap_err().code(), "already_running");
        let active = env
            .runs
            .all()
            .into_iter()
            .filter(|r| !r.state().is_terminal())
            .count();
        assert_eq!(active, 1);
        assert_eq!(env.executor.submitted().len(), 1);
    }
}
