//! `RunGitOperation`: fetch, pull, checkout, force checkout or `reset --hard` on a repository
//! in Commands mode (SDD §6.14).
//!
//! 1. One operation at a time per repository (`git_busy`).
//! 2. The impact is computed again on the server; a destructive operation needs the branch
//!    typed by the user (`GitOperationNotConfirmed`).
//! 3. The safety copy (on by default for destructive operations): `RunPlanNow` of the file
//!    task that covers the repository, waited for and pinned; without a task, `git stash`. If
//!    it fails, nothing is touched.
//! 4. The operation waits for a slot of the server: it never overlaps a backup or a restore
//!    of that server.
//! 5. Success or failure, `GitOperationPerformed` stays in the activity (audit).

use std::time::Duration;

use arka_domain::execution::RunState;
use arka_domain::shared::{GitRepoId, PlanId, RunId, VersionId};
use arka_domain::source_control::{
    BranchName, GitMode, GitOperation, GitRepository, OperationOutcome, SafetyCopy,
};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::{AppError, ConflictKind};
use crate::ports::ResolvedAccess;
use crate::source_control::SourceControlContext;
use crate::source_control::dto::{
    GitOperationDto, GitOperationResultDto, SafetyKindDto, SafetyResultDto,
};
use crate::source_control::support::{connect, covering_plan, detached, load, load_repo};
use crate::support::parse_id;

/// How often a safety backup is polled.
const SAFETY_POLL: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RunGitOperation {
    pub repo_id: String,
    pub operation: GitOperationDto,
    /// What the user typed (destructive operations).
    pub confirmation: Option<String>,
    /// Take the safety copy before a destructive operation (on by default in the UI).
    pub safety_backup: bool,
}

impl Command for RunGitOperation {
    type Output = GitOperationResultDto;
    const NAME: &'static str = "RunGitOperation";
    /// Network operations take minutes: never inside the single writer.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<GitRepoId>(&self.repo_id)?;
        GitOperation::try_from(&self.operation).map(drop)
    }
}

pub struct RunGitOperationHandler {
    ctx: SourceControlContext,
}

impl RunGitOperationHandler {
    #[must_use]
    pub fn new(ctx: &SourceControlContext) -> Self {
        Self { ctx: ctx.clone() }
    }

    /// Launches the backup of `plan` (or joins the running one) and waits for it.
    async fn backup(&self, plan: PlanId) -> Result<(RunId, Option<VersionId>), String> {
        let run_id = match self.ctx.launcher.launch(plan).await {
            Ok(run) => run,
            Err(AppError::Conflict(ConflictKind::AlreadyRunning)) => self
                .ctx
                .runs
                .find_active_by_plan(plan)
                .await
                .map_err(|e| e.to_string())?
                .map(|r| r.id())
                .ok_or_else(|| "no se encontró la copia en curso".to_owned())?,
            Err(e) => return Err(format!("no se pudo lanzar la copia previa: {e}")),
        };
        loop {
            let run = self
                .ctx
                .runs
                .get(run_id)
                .await
                .map_err(|e| e.to_string())?
                .ok_or_else(|| "la copia previa desapareció".to_owned())?;
            match run.state() {
                RunState::Succeeded => {
                    let version = run.produced_version();
                    let now = self.ctx.clock.now();
                    if let Some(id) = version
                        && let Err(e) =
                            crate::catalog_update::update_version(&*self.ctx.versions, id, |v| {
                                Ok(v.pin(now).ok())
                            })
                            .await
                    {
                        tracing::warn!(version_id = %id, error = %e, "safety backup not pinned");
                    }
                    return Ok((run_id, version));
                }
                s if s.is_terminal() => {
                    let why = run
                        .error()
                        .map_or_else(|| s.as_str().to_owned(), |e| e.message().to_owned());
                    return Err(format!("la copia previa falló ({why})"));
                }
                _ => self.ctx.sleeper.sleep(SAFETY_POLL).await,
            }
        }
    }

    async fn safety(
        &self,
        repo: &GitRepository,
        conn: &ResolvedAccess,
        operation: &GitOperation,
    ) -> Result<SafetyCopy, String> {
        match covering_plan(&*self.ctx.plans, repo.server(), repo.path())
            .await
            .map_err(|e| e.to_string())?
        {
            Some(plan) => {
                let (run, version) = self.backup(plan.id()).await?;
                Ok(SafetyCopy::Backup {
                    plan: plan.id(),
                    run,
                    version,
                })
            }
            None => {
                let message = format!("arka: antes de {}", operation.name());
                let stashed = self
                    .ctx
                    .engines
                    .operator
                    .stash(conn, repo.path(), &message, &detached())
                    .await
                    .map_err(|e| format!("git stash falló: {e}"))?;
                Ok(SafetyCopy::Stash { stashed })
            }
        }
    }

    /// Stores `GitOperationPerformed` (best effort: the result already happened).
    async fn audit(
        &self,
        repo: &mut GitRepository,
        operation: GitOperation,
        moved: (
            Option<arka_domain::source_control::CommitId>,
            Option<arka_domain::source_control::CommitId>,
        ),
        outcome: OperationOutcome,
        safety: SafetyCopy,
    ) -> Result<(), AppError> {
        repo.record_operation(
            operation,
            moved.0,
            moved.1,
            outcome,
            safety,
            self.ctx.clock.now(),
        )?;
        self.ctx.repositories.save(repo).await?;
        Ok(())
    }
}

fn safety_dto(safety: &SafetyCopy) -> SafetyResultDto {
    match safety {
        SafetyCopy::None => SafetyResultDto {
            kind: SafetyKindDto::None,
            run_id: None,
            version_id: None,
            stashed: false,
        },
        SafetyCopy::Backup { run, version, .. } => SafetyResultDto {
            kind: SafetyKindDto::Backup,
            run_id: Some(run.to_string()),
            version_id: version.map(|v| v.to_string()),
            stashed: false,
        },
        SafetyCopy::Stash { stashed } => SafetyResultDto {
            kind: SafetyKindDto::Stash,
            run_id: None,
            version_id: None,
            stashed: *stashed,
        },
    }
}

#[async_trait]
impl CommandHandler<RunGitOperation> for RunGitOperationHandler {
    async fn handle(&self, cmd: RunGitOperation) -> Result<GitOperationResultDto, AppError> {
        let id: GitRepoId = parse_id(&cmd.repo_id)?;
        let operation = GitOperation::try_from(&cmd.operation)?;
        let mut repo = load_repo(&*self.ctx.repositories, id).await?;
        repo.ensure_operable()?;
        let _guard = self
            .ctx
            .locks
            .try_lock(id)
            .ok_or(AppError::Conflict(ConflictKind::GitBusy))?;
        let server = load(&self.ctx, repo.server()).await?;
        let conn = connect(&*self.ctx.secrets, &server, repo.access()).await?;
        let ctx = detached();

        // The impact on the server right now, and the confirmation.
        let status = self
            .ctx
            .engines
            .reader(GitMode::Commands)
            .status(&conn, repo.path(), &ctx)
            .await?;
        let current = status
            .branch
            .as_deref()
            .and_then(|b| BranchName::new(b).ok());
        let impact = self
            .ctx
            .engines
            .operator
            .preview(&conn, repo.path(), &operation, &ctx)
            .await?;
        let authorization =
            operation.authorize(&impact, current.as_ref(), cmd.confirmation.as_deref())?;

        // The safety copy, before anything changes.
        let safety = if authorization.destructive && cmd.safety_backup {
            match self.safety(&repo, &conn, &operation).await {
                Ok(safety) => safety,
                Err(message) => {
                    tracing::warn!(repo_id = %id, %message, "safety copy failed; nothing was touched");
                    self.audit(
                        &mut repo,
                        operation,
                        (None, None),
                        OperationOutcome::Failed {
                            message: message.clone(),
                        },
                        SafetyCopy::None,
                    )
                    .await?;
                    return Err(AppError::Unavailable(message));
                }
            }
        } else {
            SafetyCopy::None
        };

        // Never at the same time as a backup or a restore of this server.
        let _slot = self.ctx.slots.acquire(repo.server()).await;
        let applied = self
            .ctx
            .engines
            .operator
            .apply(&conn, repo.path(), &operation, &ctx)
            .await;
        match applied {
            Ok(result) => {
                tracing::info!(repo_id = %id, operation = operation.name(), "git operation done");
                let dto = GitOperationResultDto {
                    from: result.from.as_ref().map(ToString::to_string),
                    to: result.to.as_ref().map(ToString::to_string),
                    output: result.output.clone(),
                    safety: safety_dto(&safety),
                };
                self.audit(
                    &mut repo,
                    operation,
                    (result.from, result.to),
                    OperationOutcome::Succeeded,
                    safety,
                )
                .await?;
                Ok(dto)
            }
            Err(error) => {
                self.audit(
                    &mut repo,
                    operation,
                    (
                        status
                            .head
                            .as_ref()
                            .and_then(|h| arka_domain::source_control::CommitId::new(&h.id).ok()),
                        None,
                    ),
                    OperationOutcome::Failed {
                        message: error.message.clone(),
                    },
                    safety,
                )
                .await?;
                Err(error.into())
            }
        }
    }
}

#[cfg(test)]
mod tests;
