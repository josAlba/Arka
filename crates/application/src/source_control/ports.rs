//! Ports of the SourceControl context (SDD §11.6): commands on a server, the Git readers of
//! both modes, the operator and the storage of the repositories and capabilities.

use std::sync::Arc;
use std::time::Duration;

use arka_domain::inventory::AccessKind;
use arka_domain::shared::{GitRepoId, ServerId};
use arka_domain::source_control::{CommitId, GitOperation, GitRepository, OperationImpact};
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::dto::{GitCommitDetailDto, GitGraphDto, GitStatusDto};
use crate::ports::{
    ConnectorError, ConnectorErrorKind, RepoError, ResolvedAccess, TransferContext,
};

/// Bounds of a command. The environment is fixed by the adapter (`LC_ALL=C`,
/// `GIT_TERMINAL_PROMPT=0`, `GIT_PAGER=cat`): `git` never waits for a password or a pager.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExecLimits {
    pub timeout: Duration,
    /// Bytes of output kept.
    pub max_output: usize,
}

impl Default for ExecLimits {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            max_output: 8 * 1024 * 1024,
        }
    }
}

/// The result of a command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExecOutput {
    /// `None`: killed by a signal.
    pub status: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub truncated: bool,
}

impl ExecOutput {
    #[must_use]
    pub const fn success(&self) -> bool {
        matches!(self.status, Some(0))
    }
}

/// A program and its arguments on a server (SSH exec) or on this computer; never a command
/// line built by a caller.
#[async_trait]
pub trait RemoteCommand: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    async fn run(
        &self,
        conn: &ResolvedAccess,
        cwd: Option<&RemotePath>,
        program: &str,
        args: &[String],
        limits: &ExecLimits,
        ctx: &TransferContext,
    ) -> Result<ExecOutput, ConnectorError>;
}

/// The executors by access kind (OCP: SSH and this computer register themselves).
#[derive(Clone, Default)]
pub struct RemoteCommands {
    executors: Vec<Arc<dyn RemoteCommand>>,
}

impl RemoteCommands {
    #[must_use]
    pub fn new(executors: Vec<Arc<dyn RemoteCommand>>) -> Self {
        Self { executors }
    }

    /// The executor of an access, if it can run commands at all.
    #[must_use]
    pub fn for_access(&self, access: AccessKind) -> Option<Arc<dyn RemoteCommand>> {
        self.executors.iter().find(|e| e.supports(access)).cloned()
    }
}

/// A page of the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphPage {
    pub skip: u32,
    pub limit: u32,
}

/// Reads a repository: `git` on the server (Commands) or the downloaded `.git` (ReadOnly).
/// The DTOs come without `repo_id` / `mode` filled in (the handlers know them).
#[async_trait]
pub trait GitReader: Send + Sync {
    /// Working trees below `roots` (at most `depth` levels down). The login folder of the
    /// access is always walked too.
    async fn detect(
        &self,
        conn: &ResolvedAccess,
        roots: &[RemotePath],
        depth: u8,
        ctx: &TransferContext,
    ) -> Result<Vec<RemotePath>, ConnectorError>;
    /// The top of the working tree that contains `path` (`None`: not a repository).
    async fn locate(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        ctx: &TransferContext,
    ) -> Result<Option<RemotePath>, ConnectorError>;
    async fn status(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        ctx: &TransferContext,
    ) -> Result<GitStatusDto, ConnectorError>;
    async fn graph(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        page: GraphPage,
        ctx: &TransferContext,
    ) -> Result<GitGraphDto, ConnectorError>;
    async fn commit(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        id: &CommitId,
        ctx: &TransferContext,
    ) -> Result<GitCommitDetailDto, ConnectorError>;
}

/// How an operation moved `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitOperationResult {
    pub from: Option<CommitId>,
    pub to: Option<CommitId>,
    pub output: String,
}

/// Runs operations (Commands mode only).
#[async_trait]
pub trait GitOperator: Send + Sync {
    /// What `operation` would change (nothing is touched).
    async fn preview(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        operation: &GitOperation,
        ctx: &TransferContext,
    ) -> Result<OperationImpact, ConnectorError>;
    async fn apply(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        operation: &GitOperation,
        ctx: &TransferContext,
    ) -> Result<GitOperationResult, ConnectorError>;
    /// `git stash push --include-untracked`; `false` when there was nothing to save.
    async fn stash(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        message: &str,
        ctx: &TransferContext,
    ) -> Result<bool, ConnectorError>;
}

/// The readers and the operator, by mode.
#[derive(Clone)]
pub struct GitEngines {
    pub commands: Arc<dyn GitReader>,
    pub read_only: Arc<dyn GitReader>,
    pub operator: Arc<dyn GitOperator>,
}

impl GitEngines {
    #[must_use]
    pub fn reader(&self, mode: arka_domain::source_control::GitMode) -> &Arc<dyn GitReader> {
        match mode {
            arka_domain::source_control::GitMode::Commands => &self.commands,
            arka_domain::source_control::GitMode::ReadOnly => &self.read_only,
        }
    }
}

/// `GitRepository`. `save` stores the aggregate and its events in one transaction; `delete`
/// removes the row and stores the pending events.
#[async_trait]
pub trait GitRepositoryRepository: Send + Sync {
    async fn get(&self, id: GitRepoId) -> Result<Option<GitRepository>, RepoError>;
    /// The repositories of a server, or of every server, by path.
    async fn list(&self, server: Option<ServerId>) -> Result<Vec<GitRepository>, RepoError>;
    async fn find(
        &self,
        server: ServerId,
        path: &RemotePath,
    ) -> Result<Option<GitRepository>, RepoError>;
    async fn save(&self, repo: &mut GitRepository) -> Result<(), RepoError>;
    async fn delete(&self, repo: &mut GitRepository) -> Result<(), RepoError>;
}

/// What an access can do, found by `git --version` through exec.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecCapability {
    pub server: ServerId,
    pub access: AccessKind,
    pub can_exec: bool,
    pub git_version: Option<String>,
    pub checked_at: DateTime<Utc>,
}

impl ExecCapability {
    /// `git` runs there: Commands mode.
    #[must_use]
    pub const fn runs_git(&self) -> bool {
        self.can_exec && self.git_version.is_some()
    }
}

/// The capabilities of the accesses (`git_capabilities`). Not an aggregate: the result of a
/// probe, overwritten by the next one.
#[async_trait]
pub trait ExecCapabilityStore: Send + Sync {
    async fn get(
        &self,
        server: ServerId,
        access: AccessKind,
    ) -> Result<Option<ExecCapability>, RepoError>;
    /// Of a server, or of every server.
    async fn list(&self, server: Option<ServerId>) -> Result<Vec<ExecCapability>, RepoError>;
    async fn put(&self, capability: &ExecCapability) -> Result<(), RepoError>;
}

/// A connector error for an access that cannot run commands.
#[must_use]
pub fn cannot_exec(access: AccessKind) -> ConnectorError {
    ConnectorError::new(
        ConnectorErrorKind::Unsupported,
        format!("the {access} access cannot run commands"),
    )
}
