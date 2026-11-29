//! Commands mode (SDD §6.14): `GitReader` and `GitOperator` with `git` on the server, through
//! the `RemoteCommand` of the access (SSH exec or this computer).

use std::sync::{Arc, Mutex, PoisonError};

use arka_application::ports::{ConnectorError, ResolvedAccess, TransferContext};
use arka_application::source_control::dto::{
    GitCommitDetailDto, GitGraphDto, GitModeDto, GitStatusDto,
};
use arka_application::source_control::ports::{
    ExecLimits, GitOperationResult, GitOperator, GitReader, GraphPage, RemoteCommand,
    RemoteCommands, cannot_exec,
};
use arka_domain::source_control::{
    CommitId, GitOperation, LostCommit, OperationImpact, PullStrategy,
};
use arka_domain::tasks::RemotePath;
use arka_engines::git_cli::{self, Exec, GitCli, Operation, PullMode};
use arka_engines::ssh_exec::{self, ExecRequest};
use arka_engines::{CancellationToken, EngineError};
use async_trait::async_trait;

use super::convert;
use crate::connectors::map_engine_error;

/// The port seen as an engine executor. The error of the port is kept aside so that the
/// caller gets it intact (host keys, credentials…).
struct PortExec<'a> {
    exec: Arc<dyn RemoteCommand>,
    conn: &'a ResolvedAccess,
    ctx: &'a TransferContext,
    failure: Mutex<Option<ConnectorError>>,
}

impl<'a> PortExec<'a> {
    fn new(
        commands: &RemoteCommands,
        conn: &'a ResolvedAccess,
        ctx: &'a TransferContext,
    ) -> Result<Self, ConnectorError> {
        let exec = commands
            .for_access(conn.kind())
            .ok_or_else(|| cannot_exec(conn.kind()))?;
        Ok(Self {
            exec,
            conn,
            ctx,
            failure: Mutex::new(None),
        })
    }

    /// The error of a `GitCli` call: the port's own if the run failed, else the engine's.
    fn error(&self, error: EngineError) -> ConnectorError {
        self.failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .unwrap_or_else(|| map_engine_error(error))
    }
}

#[async_trait]
impl Exec for PortExec<'_> {
    async fn exec(
        &self,
        request: &ExecRequest,
        limits: &ssh_exec::ExecLimits,
        _cancel: &CancellationToken,
    ) -> arka_engines::Result<ssh_exec::ExecOutput> {
        let cwd = request
            .cwd
            .as_deref()
            .map(RemotePath::new)
            .transpose()
            .map_err(|e| EngineError::InvalidInput(e.to_string()))?;
        let limits = ExecLimits {
            timeout: limits.timeout,
            max_output: limits.max_output,
        };
        match self
            .exec
            .run(
                self.conn,
                cwd.as_ref(),
                &request.program,
                &request.args,
                &limits,
                self.ctx,
            )
            .await
        {
            Ok(out) => Ok(ssh_exec::ExecOutput {
                status: out.status,
                stdout: out.stdout,
                stderr: out.stderr,
                truncated: out.truncated,
            }),
            Err(e) => {
                let message = e.message.clone();
                *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(e);
                Err(EngineError::Internal(message))
            }
        }
    }

    /// This computer: detection walks the folders itself instead of running `find`.
    fn is_local(&self) -> bool {
        self.conn.kind() == arka_domain::inventory::AccessKind::Local
    }
}

/// `GitReader` with `git` on the server.
pub struct CliGitReader {
    commands: RemoteCommands,
}

impl CliGitReader {
    #[must_use]
    pub const fn new(commands: RemoteCommands) -> Self {
        Self { commands }
    }
}

#[async_trait]
impl GitReader for CliGitReader {
    async fn detect(
        &self,
        conn: &ResolvedAccess,
        roots: &[RemotePath],
        depth: u8,
        ctx: &TransferContext,
    ) -> Result<Vec<RemotePath>, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        let cli = GitCli::new(&exec);
        let cancel = ctx.cancel.clone();
        let mut walk: Vec<String> = roots.iter().map(ToString::to_string).collect();
        // `~`: the login folder of a server (on this computer it is the whole home of the
        // user: only the roots of the tasks and the usual places are walked).
        if conn.kind() == arka_domain::inventory::AccessKind::Sftp
            && let Ok(home) = cli.home(&cancel).await
            && !walk
                .iter()
                .any(|r| home == *r || home.starts_with(&format!("{r}/")))
        {
            walk.push(home);
        }
        let trees = cli
            .detect(&walk, depth, &cancel)
            .await
            .map_err(|e| exec.error(e))?;
        Ok(trees
            .iter()
            .filter_map(|t| RemotePath::new(t).ok())
            .collect())
    }

    async fn locate(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        ctx: &TransferContext,
    ) -> Result<Option<RemotePath>, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        let top = GitCli::new(&exec)
            .toplevel(path.as_str(), &ctx.cancel)
            .await
            .map_err(|e| exec.error(e))?;
        Ok(top.and_then(|t| RemotePath::new(t).ok()))
    }

    async fn status(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        ctx: &TransferContext,
    ) -> Result<GitStatusDto, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        let cli = GitCli::new(&exec);
        let status = cli
            .status(repo.as_str(), &ctx.cancel)
            .await
            .map_err(|e| exec.error(e))?;
        let head = match &status.head {
            Some(head) => {
                let commit = cli
                    .summary(repo.as_str(), head, &ctx.cancel)
                    .await
                    .map_err(|e| exec.error(e))?;
                Some(convert::commit(commit))
            }
            None => None,
        };
        Ok(convert::status(status, head, GitModeDto::Commands))
    }

    async fn graph(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        page: GraphPage,
        ctx: &TransferContext,
    ) -> Result<GitGraphDto, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        let graph = GitCli::new(&exec)
            .graph(repo.as_str(), page.skip, page.limit, &ctx.cancel)
            .await
            .map_err(|e| exec.error(e))?;
        Ok(convert::graph(graph, page.skip))
    }

    async fn commit(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        id: &CommitId,
        ctx: &TransferContext,
    ) -> Result<GitCommitDetailDto, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        let detail = GitCli::new(&exec)
            .commit(repo.as_str(), id.as_str(), &ctx.cancel)
            .await
            .map_err(|e| exec.error(e))?;
        Ok(convert::detail(detail, true))
    }
}

/// The engine form of a validated operation.
fn operation(op: &GitOperation) -> Operation {
    match op {
        GitOperation::Fetch => Operation::Fetch,
        GitOperation::Pull { strategy } => Operation::Pull(match strategy {
            PullStrategy::FastForwardOnly => PullMode::FastForwardOnly,
            PullStrategy::Merge => PullMode::Merge,
            PullStrategy::Rebase => PullMode::Rebase,
        }),
        GitOperation::Checkout { branch } => Operation::Checkout {
            branch: branch.to_string(),
            force: false,
        },
        GitOperation::ForceCheckout { branch } => Operation::Checkout {
            branch: branch.to_string(),
            force: true,
        },
        GitOperation::ResetHard { to } => Operation::ResetHard { to: to.to_string() },
    }
}

fn commit_id(raw: Option<String>) -> Option<CommitId> {
    raw.and_then(|r| CommitId::new(r).ok())
}

/// `GitOperator` with `git` on the server.
pub struct CliGitOperator {
    commands: RemoteCommands,
}

impl CliGitOperator {
    #[must_use]
    pub const fn new(commands: RemoteCommands) -> Self {
        Self { commands }
    }
}

#[async_trait]
impl GitOperator for CliGitOperator {
    async fn preview(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        op: &GitOperation,
        ctx: &TransferContext,
    ) -> Result<OperationImpact, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        let impact: git_cli::Impact = GitCli::new(&exec)
            .preview(repo.as_str(), &operation(op), &ctx.cancel)
            .await
            .map_err(|e| exec.error(e))?;
        Ok(OperationImpact {
            modified: impact.modified,
            untracked: impact.untracked,
            lost_commits: impact
                .lost
                .into_iter()
                .filter_map(|(id, summary)| {
                    CommitId::new(id).ok().map(|id| LostCommit { id, summary })
                })
                .collect(),
            lost_commits_total: impact.lost_total,
            target: commit_id(impact.target),
            incoming: impact.incoming,
        })
    }

    async fn apply(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        op: &GitOperation,
        ctx: &TransferContext,
    ) -> Result<GitOperationResult, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        let applied = GitCli::new(&exec)
            .apply(repo.as_str(), &operation(op), &ctx.cancel)
            .await
            .map_err(|e| exec.error(e))?;
        Ok(GitOperationResult {
            from: commit_id(applied.from),
            to: commit_id(applied.to),
            output: applied.output,
        })
    }

    async fn stash(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        message: &str,
        ctx: &TransferContext,
    ) -> Result<bool, ConnectorError> {
        let exec = PortExec::new(&self.commands, conn, ctx)?;
        GitCli::new(&exec)
            .stash(repo.as_str(), message, &ctx.cancel)
            .await
            .map_err(|e| exec.error(e))
    }
}
