//! `CancelRestore`: asks the executor to cancel a running job (its pipeline cleans up and
//! ends it `Cancelled`). A queued job the executor does not run is cancelled here; a job left
//! running by a crash is closed as failed by the start-up recovery.

use std::sync::Arc;

use arka_domain::restore::RestoreState;
use arka_domain::shared::RestoreId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::execution::RestoreContext;
use crate::ports::{Clock, RestoreExecutor, RestoreRepository};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CancelRestore {
    pub restore_id: String,
}

impl Command for CancelRestore {
    type Output = ();
    const NAME: &'static str = "CancelRestore";
    /// It must not hold a write transaction while the pipeline saves the job.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<RestoreId>(&self.restore_id).map(drop)
    }
}

pub struct CancelRestoreHandler {
    restores: Arc<dyn RestoreRepository>,
    executor: Arc<dyn RestoreExecutor>,
    clock: Arc<dyn Clock>,
}

impl CancelRestoreHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, restore: &RestoreContext) -> Self {
        Self {
            restores: ctx.restores.clone(),
            executor: restore.executor.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<CancelRestore> for CancelRestoreHandler {
    async fn handle(&self, cmd: CancelRestore) -> Result<(), AppError> {
        let id: RestoreId = parse_id(&cmd.restore_id)?;
        let job = self
            .restores
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("restore", id))?;
        if !job.state().is_terminal() && self.executor.cancel(id) {
            tracing::info!(restore_id = %id, "restore cancellation requested");
            return Ok(());
        }
        // Decide on the current state (the executor may have just finished it).
        let mut job = self
            .restores
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("restore", id))?;
        match job.state() {
            RestoreState::Queued => {
                job.cancel(self.clock.now())?;
                self.restores.save(&mut job).await?;
                Ok(())
            }
            // Nothing executes it: the start-up recovery closes it.
            RestoreState::Running => Err(AppError::Unavailable(
                "the restore is not running in this session".into(),
            )),
            _ => {
                job.cancel(self.clock.now())?;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::restore::{NewRestoreItem, RestoreJob, RestoreTarget};
    use arka_domain::shared::RestoreItemId;
    use arka_domain::tasks::{RemotePath, SourceKind};
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, sftp_access};

    fn queued(env: &TestEnv) -> RestoreId {
        let server = env.seed_server("web-01", vec![sftp_access(None)]);
        let plan = env.seed_files_plan(&server, "/var/www");
        let v = env.seed_version(&plan, env.clock.now(), 10);
        assert_eq!(v.kind(), SourceKind::Files);
        let mut job = RestoreJob::queue(
            RestoreId::new(),
            vec![NewRestoreItem {
                id: RestoreItemId::new(),
                version: &v,
                target: RestoreTarget::LocalFolder {
                    path: RemotePath::new("/tmp/x").unwrap(),
                    conflict: arka_domain::restore::ConflictPolicy::Skip,
                    subset: vec![],
                },
                target_server: None,
                resource_plan: None,
            }],
            None,
            false,
            env.clock.now(),
        )
        .unwrap();
        block_on(env.restores.save(&mut job)).unwrap();
        job.id()
    }

    #[test]
    fn running_jobs_are_cancelled_through_the_executor() {
        let env = TestEnv::new();
        let id = queued(&env);
        env.restore.executor.submit(id).unwrap();
        block_on(env.restore_commands().dispatch(CancelRestore {
            restore_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(env.restore.executor.cancelled(), vec![id]);
        assert_eq!(
            env.restore_job(id).state(),
            RestoreState::Queued,
            "the pipeline ends it"
        );
    }

    #[test]
    fn a_queued_job_unknown_to_the_executor_is_cancelled_here() {
        let env = TestEnv::new();
        let id = queued(&env);
        block_on(env.restore_commands().dispatch(CancelRestore {
            restore_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(env.restore_job(id).state(), RestoreState::Cancelled);
        // A finished job cannot be cancelled.
        let err = block_on(env.restore_commands().dispatch(CancelRestore {
            restore_id: id.to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
        let err = block_on(env.restore_commands().dispatch(CancelRestore {
            restore_id: RestoreId::new().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
