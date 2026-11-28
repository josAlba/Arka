//! In-memory fakes of the Git ports and [`GitEnv`], a wired SourceControl context for tests
//! (feature `testing`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::missing_panics_doc
)]

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use arka_domain::inventory::{AccessKind, Server};
use arka_domain::shared::{GitRepoId, ServerId};
use arka_domain::source_control::{
    CommitId, GitMode, GitOperation, GitRepository, GitRepositoryParts, OperationImpact,
};
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use futures::executor::block_on;

use super::SourceControlContext;
use super::dto::{GitCommitDetailDto, GitCommitDto, GitGraphDto, GitModeDto, GitStatusDto};
use super::ports::{
    ExecCapability, ExecCapabilityStore, ExecLimits, ExecOutput, GitEngines, GitOperationResult,
    GitOperator, GitReader, GitRepositoryRepository, GraphPage, RemoteCommand, RemoteCommands,
};
use super::support::RepoLocks;
use crate::bus::{CommandBus, QueryBus};
use crate::ports::{
    ConnectorError, ConnectorErrorKind, RepoError, ResolvedAccess, ServerSlot, ServerSlots,
    TransferContext,
};
use crate::testing::{MemoryOutbox, TestEnv, lock, sftp_access};

/// A copy of a repository at another version (what a repository stores).
#[must_use]
pub fn repo_at(r: &GitRepository, version: u64) -> GitRepository {
    GitRepository::restore(GitRepositoryParts {
        id: r.id(),
        server: r.server(),
        access: r.access(),
        path: r.path().clone(),
        mode: r.mode(),
        detected_at: r.detected_at(),
        pinned: r.is_pinned(),
        version,
    })
}

pub struct MemoryGitRepositories {
    items: Mutex<Vec<GitRepository>>,
    outbox: Arc<MemoryOutbox>,
}

impl MemoryGitRepositories {
    #[must_use]
    pub fn new(outbox: Arc<MemoryOutbox>) -> Self {
        Self {
            items: Mutex::default(),
            outbox,
        }
    }

    #[must_use]
    pub fn all(&self) -> Vec<GitRepository> {
        lock(&self.items).clone()
    }
}

#[async_trait]
impl GitRepositoryRepository for MemoryGitRepositories {
    async fn get(&self, id: GitRepoId) -> Result<Option<GitRepository>, RepoError> {
        Ok(lock(&self.items).iter().find(|r| r.id() == id).cloned())
    }

    async fn list(&self, server: Option<ServerId>) -> Result<Vec<GitRepository>, RepoError> {
        let mut out: Vec<_> = lock(&self.items)
            .iter()
            .filter(|r| server.is_none_or(|s| r.server() == s))
            .cloned()
            .collect();
        out.sort_by(|a, b| a.path().cmp(b.path()));
        Ok(out)
    }

    async fn find(
        &self,
        server: ServerId,
        path: &RemotePath,
    ) -> Result<Option<GitRepository>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|r| r.server() == server && r.path() == path)
            .cloned())
    }

    async fn save(&self, repo: &mut GitRepository) -> Result<(), RepoError> {
        let events = repo.pull_events();
        let mut items = lock(&self.items);
        let conflict = || RepoError::Conflict {
            entity: "git_repository",
            id: repo.id().to_string(),
        };
        let stored = items.iter().position(|r| r.id() == repo.id());
        match stored {
            Some(i) if items[i].version() != repo.version() => return Err(conflict()),
            None if repo.version() != 0 => return Err(conflict()),
            _ => {}
        }
        if items
            .iter()
            .any(|r| r.id() != repo.id() && r.server() == repo.server() && r.path() == repo.path())
        {
            return Err(conflict());
        }
        let next = repo_at(repo, repo.version() + 1);
        match stored {
            Some(i) => items[i] = next.clone(),
            None => items.push(next.clone()),
        }
        *repo = next;
        self.outbox.push(events);
        Ok(())
    }

    async fn delete(&self, repo: &mut GitRepository) -> Result<(), RepoError> {
        let events = repo.pull_events();
        lock(&self.items).retain(|r| r.id() != repo.id());
        self.outbox.push(events);
        Ok(())
    }
}

#[derive(Default)]
pub struct MemoryCapabilities {
    items: Mutex<Vec<ExecCapability>>,
}

#[async_trait]
impl ExecCapabilityStore for MemoryCapabilities {
    async fn get(
        &self,
        server: ServerId,
        access: AccessKind,
    ) -> Result<Option<ExecCapability>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .find(|c| c.server == server && c.access == access)
            .cloned())
    }

    async fn list(&self, server: Option<ServerId>) -> Result<Vec<ExecCapability>, RepoError> {
        Ok(lock(&self.items)
            .iter()
            .filter(|c| server.is_none_or(|s| c.server == s))
            .cloned()
            .collect())
    }

    async fn put(&self, capability: &ExecCapability) -> Result<(), RepoError> {
        let mut items = lock(&self.items);
        items.retain(|c| !(c.server == capability.server && c.access == capability.access));
        items.push(capability.clone());
        Ok(())
    }
}

/// What `git --version` answers.
#[derive(Debug, Clone, PartialEq, Eq)]
enum VersionAnswer {
    Version(Option<String>),
    RefuseExec,
}

/// `RemoteCommand` that only knows `git --version`.
pub struct FakeRemoteCommand {
    answer: Mutex<VersionAnswer>,
    calls: Mutex<Vec<(String, Vec<String>)>>,
}

impl Default for FakeRemoteCommand {
    fn default() -> Self {
        Self {
            answer: Mutex::new(VersionAnswer::Version(Some("2.43.0".into()))),
            calls: Mutex::default(),
        }
    }
}

impl FakeRemoteCommand {
    /// `None`: `git` is not installed (exit 127).
    pub fn answer_version(&self, version: Option<&str>) {
        *lock(&self.answer) = VersionAnswer::Version(version.map(str::to_owned));
    }

    /// The login refuses `exec` (an `internal-sftp` account).
    pub fn refuse_exec(&self) {
        *lock(&self.answer) = VersionAnswer::RefuseExec;
    }

    #[must_use]
    pub fn calls(&self) -> Vec<(String, Vec<String>)> {
        lock(&self.calls).clone()
    }
}

#[async_trait]
impl RemoteCommand for FakeRemoteCommand {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::Sftp | AccessKind::Local)
    }

    async fn run(
        &self,
        _conn: &ResolvedAccess,
        _cwd: Option<&RemotePath>,
        program: &str,
        args: &[String],
        _limits: &ExecLimits,
        _ctx: &TransferContext,
    ) -> Result<ExecOutput, ConnectorError> {
        lock(&self.calls).push((program.to_owned(), args.to_vec()));
        match lock(&self.answer).clone() {
            VersionAnswer::RefuseExec => Err(ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "exec refused",
            )),
            VersionAnswer::Version(Some(v)) => Ok(ExecOutput {
                status: Some(0),
                stdout: format!("git version {v}\n").into_bytes(),
                ..ExecOutput::default()
            }),
            VersionAnswer::Version(None) => Ok(ExecOutput {
                status: Some(127),
                stderr: b"sh: git: command not found".to_vec(),
                ..ExecOutput::default()
            }),
        }
    }
}

pub const HEAD: &str = "1111111111111111111111111111111111111111";
pub const PARENT: &str = "2222222222222222222222222222222222222222";

fn commit_dto(id: &str, parents: &[&str], summary: &str) -> GitCommitDto {
    GitCommitDto {
        id: id.to_owned(),
        parents: parents.iter().map(|p| (*p).to_owned()).collect(),
        author_name: "Ana".into(),
        author_email: "ana@example.com".into(),
        authored_at: "2026-11-27T10:00:00Z".into(),
        summary: summary.to_owned(),
    }
}

/// A `GitReader` over a fixed repository: two commits on `main`.
pub struct FakeGitReader {
    trees: Mutex<Vec<String>>,
    branch: Mutex<Option<String>>,
    detect_calls: Mutex<Vec<Vec<String>>>,
    reads: AtomicUsize,
}

impl Default for FakeGitReader {
    fn default() -> Self {
        Self {
            trees: Mutex::default(),
            branch: Mutex::new(Some("main".into())),
            detect_calls: Mutex::default(),
            reads: AtomicUsize::new(0),
        }
    }
}

impl FakeGitReader {
    /// The working trees a detection finds (also what `locate` answers).
    pub fn set_trees(&self, trees: &[&str]) {
        *lock(&self.trees) = trees.iter().map(|t| (*t).to_owned()).collect();
    }

    pub fn set_branch(&self, branch: Option<&str>) {
        *lock(&self.branch) = branch.map(str::to_owned);
    }

    #[must_use]
    pub fn detect_calls(&self) -> Vec<Vec<String>> {
        lock(&self.detect_calls).clone()
    }

    #[must_use]
    pub fn reads(&self) -> usize {
        self.reads.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl GitReader for FakeGitReader {
    async fn detect(
        &self,
        _conn: &ResolvedAccess,
        roots: &[RemotePath],
        _depth: u8,
        _ctx: &TransferContext,
    ) -> Result<Vec<RemotePath>, ConnectorError> {
        lock(&self.detect_calls).push(roots.iter().map(ToString::to_string).collect());
        Ok(lock(&self.trees)
            .iter()
            .map(|t| RemotePath::new(t).unwrap())
            .collect())
    }

    async fn locate(
        &self,
        _conn: &ResolvedAccess,
        path: &RemotePath,
        _ctx: &TransferContext,
    ) -> Result<Option<RemotePath>, ConnectorError> {
        Ok(lock(&self.trees)
            .iter()
            .map(|t| RemotePath::new(t).unwrap())
            .find(|t| arka_domain::source_control::is_within(path, t)))
    }

    async fn status(
        &self,
        _conn: &ResolvedAccess,
        _repo: &RemotePath,
        _ctx: &TransferContext,
    ) -> Result<GitStatusDto, ConnectorError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        Ok(GitStatusDto {
            repo_id: String::new(),
            mode: GitModeDto::Commands,
            branch: lock(&self.branch).clone(),
            head: Some(commit_dto(HEAD, &[PARENT], "Second")),
            upstream: Some("origin/main".into()),
            ahead: 0,
            behind: 1,
            changes: vec![],
            changes_truncated: false,
            probable: false,
        })
    }

    async fn graph(
        &self,
        _conn: &ResolvedAccess,
        _repo: &RemotePath,
        page: GraphPage,
        _ctx: &TransferContext,
    ) -> Result<GitGraphDto, ConnectorError> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let all = [
            commit_dto(HEAD, &[PARENT], "Second"),
            commit_dto(PARENT, &[], "First"),
        ];
        Ok(GitGraphDto {
            commits: all
                .into_iter()
                .skip(page.skip as usize)
                .take(page.limit as usize)
                .collect(),
            refs: vec![],
            head: Some(HEAD.into()),
            head_branch: lock(&self.branch).clone(),
            has_more: false,
            skip: page.skip,
        })
    }

    async fn commit(
        &self,
        _conn: &ResolvedAccess,
        _repo: &RemotePath,
        id: &CommitId,
        _ctx: &TransferContext,
    ) -> Result<GitCommitDetailDto, ConnectorError> {
        if id.as_str() != HEAD {
            return Err(ConnectorError::new(
                ConnectorErrorKind::NotFound,
                "unknown commit",
            ));
        }
        Ok(GitCommitDetailDto {
            commit: commit_dto(HEAD, &[PARENT], "Second"),
            message: "Second\n\nbody".into(),
            committer_name: "Ana".into(),
            committer_email: "ana@example.com".into(),
            committed_at: "2026-11-27T10:00:00Z".into(),
            files: vec![],
            files_available: true,
        })
    }
}

/// A `GitOperator` with a configurable impact; records what ran.
#[derive(Default)]
pub struct FakeGitOperator {
    impact: Mutex<OperationImpact>,
    applied: Mutex<Vec<GitOperation>>,
    stashes: AtomicUsize,
    fail_apply: Mutex<Option<String>>,
    /// Observes the order of events (`stash`, `apply`…), shared with other fakes.
    pub journal: Arc<Mutex<Vec<String>>>,
}

impl FakeGitOperator {
    pub fn set_impact(&self, impact: OperationImpact) {
        *lock(&self.impact) = impact;
    }

    pub fn fail_next_apply(&self, message: &str) {
        *lock(&self.fail_apply) = Some(message.to_owned());
    }

    #[must_use]
    pub fn applied(&self) -> Vec<GitOperation> {
        lock(&self.applied).clone()
    }

    #[must_use]
    pub fn stashes(&self) -> usize {
        self.stashes.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl GitOperator for FakeGitOperator {
    async fn preview(
        &self,
        _conn: &ResolvedAccess,
        _repo: &RemotePath,
        _operation: &GitOperation,
        _ctx: &TransferContext,
    ) -> Result<OperationImpact, ConnectorError> {
        Ok(lock(&self.impact).clone())
    }

    async fn apply(
        &self,
        _conn: &ResolvedAccess,
        _repo: &RemotePath,
        operation: &GitOperation,
        _ctx: &TransferContext,
    ) -> Result<GitOperationResult, ConnectorError> {
        lock(&self.journal).push(format!("apply {}", operation.name()));
        if let Some(message) = lock(&self.fail_apply).take() {
            return Err(ConnectorError::new(ConnectorErrorKind::Protocol, message));
        }
        lock(&self.applied).push(operation.clone());
        Ok(GitOperationResult {
            from: Some(CommitId::new(HEAD).unwrap()),
            to: Some(CommitId::new(PARENT).unwrap()),
            output: "done".into(),
        })
    }

    async fn stash(
        &self,
        _conn: &ResolvedAccess,
        _repo: &RemotePath,
        _message: &str,
        _ctx: &TransferContext,
    ) -> Result<bool, ConnectorError> {
        lock(&self.journal).push("stash".into());
        self.stashes.fetch_add(1, Ordering::SeqCst);
        Ok(true)
    }
}

/// Slots that record the order in which they were taken (`journal`).
pub struct JournalSlots {
    pub journal: Arc<Mutex<Vec<String>>>,
    acquired: Mutex<HashMap<ServerId, usize>>,
}

#[async_trait]
impl ServerSlots for JournalSlots {
    async fn acquire(&self, server: ServerId) -> ServerSlot {
        lock(&self.journal).push("slot".into());
        *lock(&self.acquired).entry(server).or_default() += 1;
        ServerSlot::new(())
    }
}

/// The Git context over the fakes of [`TestEnv`] (servers, plans, runs, versions and the
/// fake backup launcher of the restores).
pub struct GitEnv {
    pub base: TestEnv,
    pub repos: Arc<MemoryGitRepositories>,
    pub capabilities: Arc<MemoryCapabilities>,
    pub exec: Arc<FakeRemoteCommand>,
    pub reader: Arc<FakeGitReader>,
    pub operator: Arc<FakeGitOperator>,
    pub slots: Arc<JournalSlots>,
    pub journal: Arc<Mutex<Vec<String>>>,
    pub ctx: SourceControlContext,
}

impl Default for GitEnv {
    fn default() -> Self {
        Self::new()
    }
}

impl GitEnv {
    #[must_use]
    pub fn new() -> Self {
        Self::with_slots(None)
    }

    /// With other server slots (the real executor in concurrency tests).
    #[must_use]
    pub fn with_slots(slots: Option<Arc<dyn ServerSlots>>) -> Self {
        let base = TestEnv::new();
        let journal = Arc::new(Mutex::new(Vec::new()));
        let repos = Arc::new(MemoryGitRepositories::new(base.outbox.clone()));
        let capabilities = Arc::new(MemoryCapabilities::default());
        let exec = Arc::new(FakeRemoteCommand::default());
        let reader = Arc::new(FakeGitReader::default());
        let operator = Arc::new(FakeGitOperator {
            journal: journal.clone(),
            ..FakeGitOperator::default()
        });
        let journal_slots = Arc::new(JournalSlots {
            journal: journal.clone(),
            acquired: Mutex::default(),
        });
        let ctx = SourceControlContext {
            servers: base.servers.clone(),
            plans: base.plans.clone(),
            runs: base.runs.clone(),
            versions: base.versions.clone(),
            repositories: repos.clone(),
            capabilities: capabilities.clone(),
            engines: GitEngines {
                commands: reader.clone(),
                read_only: reader.clone(),
                operator: operator.clone(),
            },
            commands: RemoteCommands::new(vec![exec.clone()]),
            secrets: base.secrets.clone(),
            slots: slots.unwrap_or_else(|| journal_slots.clone()),
            launcher: base.restore.launcher.clone(),
            sleeper: base.sleeper.clone(),
            clock: base.clock.clone(),
            locks: Arc::new(RepoLocks::default()),
        };
        Self {
            base,
            repos,
            capabilities,
            exec,
            reader,
            operator,
            slots: journal_slots,
            journal,
            ctx,
        }
    }

    #[must_use]
    pub fn commands(&self) -> CommandBus {
        super::register_commands(CommandBus::builder_without_transactions(), &self.ctx).build()
    }

    #[must_use]
    pub fn queries(&self) -> QueryBus {
        super::register_queries(QueryBus::builder(), &self.ctx).build()
    }

    /// A server with a trusted SFTP access (and its password in the keychain).
    pub fn sftp_server(&self, name: &str) -> Server {
        let server = self
            .base
            .seed_server(name, vec![sftp_access(Some(crate::testing::FINGERPRINT))]);
        self.base.secrets.insert(&format!("arka/{name}/sftp"), "pw");
        server
    }

    /// A known repository (no events in the outbox).
    pub fn seed_repo(&self, server: &Server, path: &str, mode: GitMode) -> GitRepoId {
        let mut repo = GitRepository::detect(
            server.id(),
            AccessKind::Sftp,
            RemotePath::new(path).unwrap(),
            mode,
            self.base.clock.now(),
        )
        .unwrap();
        repo.pull_events();
        block_on(self.repos.save(&mut repo)).unwrap();
        repo.id()
    }

    #[must_use]
    pub fn repo(&self, id: GitRepoId) -> GitRepository {
        block_on(self.repos.get(id)).unwrap().unwrap()
    }

    #[must_use]
    pub fn journal(&self) -> Vec<String> {
        lock(&self.journal).clone()
    }
}
