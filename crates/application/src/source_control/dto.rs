//! DTOs of the Git view (SDD §14.10, §15). The live reads of the readers (status, graph,
//! commit) are already in this shape: there is no domain model of the state of a repository.

use arka_domain::source_control::{
    BranchName, CommitRef, GitMode, GitOperation, GitRepository, OperationImpact, PullStrategy,
};

use crate::dto::{AccessKindDto, timestamp};
use crate::error::AppError;

macro_rules! ipc {
    ($($item:item)*) => {
        $(
            #[cfg_attr(
                feature = "ipc",
                derive(serde::Serialize, serde::Deserialize, specta::Type),
                serde(rename_all = "camelCase")
            )]
            $item
        )*
    };
}

ipc! {
/// `'commands'` (git runs on the server) or `'readOnly'` (only `.git` is read).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitModeDto {
    Commands,
    ReadOnly,
}

/// A repository Arka knows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRepositoryDto {
    pub id: String,
    pub server_id: String,
    pub access: AccessKindDto,
    pub path: String,
    /// The last segment of the path (`shop` for `/var/www/shop`).
    pub name: String,
    pub mode: GitModeDto,
    pub detected_at: String,
    /// Added by hand: a detection never forgets it.
    pub pinned: bool,
}

/// What an access can do (`git --version` through exec when the access is tested).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecCapabilityDto {
    pub server_id: String,
    pub access: AccessKindDto,
    pub can_exec: bool,
    /// `2.43.0`; `None` when `git` is not installed (or the access cannot run commands).
    pub git_version: Option<String>,
    pub checked_at: String,
}

/// The repositories (of a server, or of all) and the capabilities of their accesses.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitRepositoriesDto {
    pub repositories: Vec<GitRepositoryDto>,
    pub capabilities: Vec<ExecCapabilityDto>,
}

/// Result of `DetectGitRepositories`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitDetectionDto {
    /// Every repository of the server after the detection.
    pub repositories: Vec<GitRepositoryDto>,
    /// How many were new.
    pub added: u32,
    /// The roots that were walked.
    pub roots: Vec<String>,
    pub mode: GitModeDto,
    pub access: AccessKindDto,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitChangeKindDto {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

/// A changed path of the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFileChangeDto {
    pub path: String,
    pub orig_path: Option<String>,
    pub kind: GitChangeKindDto,
    pub staged: bool,
}

/// The live state of a repository (header of the view).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitStatusDto {
    pub repo_id: String,
    pub mode: GitModeDto,
    /// `None`: detached `HEAD`.
    pub branch: Option<String>,
    /// The commit of `HEAD` (`None` before the first commit).
    pub head: Option<GitCommitDto>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub changes: Vec<GitFileChangeDto>,
    pub changes_truncated: bool,
    /// The changes are guessed from sizes and dates (read-only mode).
    pub probable: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GitRefKindDto {
    Local,
    Remote,
    Tag,
}

/// A branch or tag of the graph (pill).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRefDto {
    pub name: String,
    pub kind: GitRefKindDto,
    pub target: String,
    pub upstream: Option<String>,
}

/// A node of the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitDto {
    pub id: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: String,
    pub summary: String,
}

/// A page of the graph, children before parents.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitGraphDto {
    pub commits: Vec<GitCommitDto>,
    pub refs: Vec<GitRefDto>,
    pub head: Option<String>,
    pub head_branch: Option<String>,
    pub has_more: bool,
    pub skip: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitChangedFileDto {
    pub path: String,
    pub old_path: Option<String>,
    pub kind: GitChangeKindDto,
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
}

/// The side panel of a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommitDetailDto {
    pub commit: GitCommitDto,
    pub message: String,
    pub committer_name: String,
    pub committer_email: String,
    pub committed_at: String,
    pub files: Vec<GitChangedFileDto>,
    /// `false` in read-only mode (the trees are not compared).
    pub files_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PullStrategyDto {
    #[default]
    FfOnly,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostCommitDto {
    pub id: String,
    pub summary: String,
}

/// What an operation would change.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitImpactDto {
    pub modified: Vec<String>,
    pub untracked: Vec<String>,
    pub lost_commits: Vec<LostCommitDto>,
    pub lost_commits_total: u32,
    pub target: Option<String>,
    pub incoming: u32,
}

/// The safety copy offered before (or taken by) an operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SafetyKindDto {
    None,
    Backup,
    Stash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyOptionDto {
    pub kind: SafetyKindDto,
    /// The file task that covers the repository (`kind: 'backup'`).
    pub plan_id: Option<String>,
    pub plan_name: Option<String>,
}

/// Result of `PreviewGitOperation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitPreviewDto {
    pub operation: GitOperationDto,
    pub impact: GitImpactDto,
    pub destructive: bool,
    /// What the user must type (destructive operations only).
    pub confirmation_word: Option<String>,
    /// The safety copy that would be taken (on by default for destructive operations).
    pub safety: SafetyOptionDto,
    pub current_branch: Option<String>,
}

/// The safety copy taken by an operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SafetyResultDto {
    pub kind: SafetyKindDto,
    pub run_id: Option<String>,
    pub version_id: Option<String>,
    pub stashed: bool,
}

/// Result of `RunGitOperation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOperationResultDto {
    pub from: Option<String>,
    pub to: Option<String>,
    /// What git printed (trimmed).
    pub output: String,
    pub safety: SafetyResultDto,
}
}

/// An operation as sent by the UI.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum GitOperationDto {
    Fetch,
    Pull { strategy: PullStrategyDto },
    Checkout { branch: String },
    ForceCheckout { branch: String },
    ResetHard { to: String },
}

impl TryFrom<&GitOperationDto> for GitOperation {
    type Error = AppError;

    fn try_from(dto: &GitOperationDto) -> Result<Self, AppError> {
        Ok(match dto {
            GitOperationDto::Fetch => Self::Fetch,
            GitOperationDto::Pull { strategy } => Self::Pull {
                strategy: (*strategy).into(),
            },
            GitOperationDto::Checkout { branch } => Self::Checkout {
                branch: BranchName::new(branch)?,
            },
            GitOperationDto::ForceCheckout { branch } => Self::ForceCheckout {
                branch: BranchName::new(branch)?,
            },
            GitOperationDto::ResetHard { to } => Self::ResetHard {
                to: CommitRef::parse(to)?,
            },
        })
    }
}

impl From<PullStrategyDto> for PullStrategy {
    fn from(dto: PullStrategyDto) -> Self {
        match dto {
            PullStrategyDto::FfOnly => Self::FastForwardOnly,
            PullStrategyDto::Merge => Self::Merge,
            PullStrategyDto::Rebase => Self::Rebase,
        }
    }
}

impl From<GitMode> for GitModeDto {
    fn from(mode: GitMode) -> Self {
        match mode {
            GitMode::Commands => Self::Commands,
            GitMode::ReadOnly => Self::ReadOnly,
        }
    }
}

impl From<&OperationImpact> for GitImpactDto {
    fn from(impact: &OperationImpact) -> Self {
        Self {
            modified: impact.modified.clone(),
            untracked: impact.untracked.clone(),
            lost_commits: impact
                .lost_commits
                .iter()
                .map(|c| LostCommitDto {
                    id: c.id.to_string(),
                    summary: c.summary.clone(),
                })
                .collect(),
            lost_commits_total: impact.lost_commits_total,
            target: impact.target.as_ref().map(ToString::to_string),
            incoming: impact.incoming,
        }
    }
}

impl From<&GitRepository> for GitRepositoryDto {
    fn from(repo: &GitRepository) -> Self {
        let path = repo.path().as_str();
        Self {
            id: repo.id().to_string(),
            server_id: repo.server().to_string(),
            access: repo.access().into(),
            path: path.to_owned(),
            name: path
                .rsplit('/')
                .find(|s| !s.is_empty())
                .unwrap_or("/")
                .to_owned(),
            mode: repo.mode().into(),
            detected_at: timestamp(repo.detected_at()),
            pinned: repo.is_pinned(),
        }
    }
}
