//! Domain events of the SourceControl context (SDD §6.14). They travel as
//! [`crate::DomainEvent::SourceControl`] and every one reaches the activity log (category
//! `git`), so the operations are audited.

use chrono::{DateTime, Utc};

use super::{CommitId, GitMode, GitOperation, OperationOutcome, SafetyCopy};
use crate::inventory::AccessKind;
use crate::shared::{GitRepoId, ServerId};
use crate::tasks::RemotePath;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceControlEvent {
    /// Found by a detection of the server.
    GitRepositoryDetected {
        repo_id: GitRepoId,
        server_id: ServerId,
        access: AccessKind,
        path: RemotePath,
        mode: GitMode,
        occurred_at: DateTime<Utc>,
    },
    /// Added by hand (a path typed by the user).
    GitRepositoryAdded {
        repo_id: GitRepoId,
        server_id: ServerId,
        access: AccessKind,
        path: RemotePath,
        mode: GitMode,
        occurred_at: DateTime<Utc>,
    },
    GitRepositoryRemoved {
        repo_id: GitRepoId,
        server_id: ServerId,
        path: RemotePath,
        occurred_at: DateTime<Utc>,
    },
    /// An operation ran (or failed) on the repository.
    GitOperationPerformed {
        repo_id: GitRepoId,
        server_id: ServerId,
        path: RemotePath,
        operation: GitOperation,
        from_commit: Option<CommitId>,
        to_commit: Option<CommitId>,
        outcome: OperationOutcome,
        safety: SafetyCopy,
        occurred_at: DateTime<Utc>,
    },
}

impl SourceControlEvent {
    #[must_use]
    pub const fn occurred_at(&self) -> DateTime<Utc> {
        match self {
            Self::GitRepositoryDetected { occurred_at, .. }
            | Self::GitRepositoryAdded { occurred_at, .. }
            | Self::GitRepositoryRemoved { occurred_at, .. }
            | Self::GitOperationPerformed { occurred_at, .. } => *occurred_at,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::GitRepositoryDetected { .. } => "GitRepositoryDetected",
            Self::GitRepositoryAdded { .. } => "GitRepositoryAdded",
            Self::GitRepositoryRemoved { .. } => "GitRepositoryRemoved",
            Self::GitOperationPerformed { .. } => "GitOperationPerformed",
        }
    }

    #[must_use]
    pub const fn server_id(&self) -> ServerId {
        match self {
            Self::GitRepositoryDetected { server_id, .. }
            | Self::GitRepositoryAdded { server_id, .. }
            | Self::GitRepositoryRemoved { server_id, .. }
            | Self::GitOperationPerformed { server_id, .. } => *server_id,
        }
    }

    #[must_use]
    pub const fn repo_id(&self) -> GitRepoId {
        match self {
            Self::GitRepositoryDetected { repo_id, .. }
            | Self::GitRepositoryAdded { repo_id, .. }
            | Self::GitRepositoryRemoved { repo_id, .. }
            | Self::GitOperationPerformed { repo_id, .. } => *repo_id,
        }
    }
}
