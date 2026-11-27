//! JSON of the SourceControl events (`outbox.payload_json`, `event.kind` = its name).

use arka_application::ports::RepoError;
use arka_domain::source_control::{
    BranchName, CommitId, CommitRef, GitMode, GitOperation, OperationOutcome, PullStrategy,
    SafetyCopy, SourceControlEvent,
};
use serde::{Deserialize, Serialize};

use crate::persistence::codec::{parse, parse_ts, ts, valid};
use crate::persistence::model::enums;

pub(crate) fn mode_str(mode: GitMode) -> &'static str {
    mode.as_str()
}

pub(crate) fn mode_of(raw: &str) -> Result<GitMode, RepoError> {
    match raw {
        "commands" => Ok(GitMode::Commands),
        "read_only" => Ok(GitMode::ReadOnly),
        other => Err(crate::persistence::codec::corrupt(format!(
            "git mode {other}"
        ))),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum OperationJson {
    Fetch,
    Pull { strategy: String },
    Checkout { branch: String },
    ForceCheckout { branch: String },
    ResetHard { to: String },
}

impl From<&GitOperation> for OperationJson {
    fn from(op: &GitOperation) -> Self {
        match op {
            GitOperation::Fetch => Self::Fetch,
            GitOperation::Pull { strategy } => Self::Pull {
                strategy: strategy.as_str().to_owned(),
            },
            GitOperation::Checkout { branch } => Self::Checkout {
                branch: branch.to_string(),
            },
            GitOperation::ForceCheckout { branch } => Self::ForceCheckout {
                branch: branch.to_string(),
            },
            GitOperation::ResetHard { to } => Self::ResetHard { to: to.to_string() },
        }
    }
}

impl OperationJson {
    fn into_domain(self) -> Result<GitOperation, RepoError> {
        Ok(match self {
            Self::Fetch => GitOperation::Fetch,
            Self::Pull { strategy } => GitOperation::Pull {
                strategy: match strategy.as_str() {
                    "merge" => PullStrategy::Merge,
                    "rebase" => PullStrategy::Rebase,
                    _ => PullStrategy::FastForwardOnly,
                },
            },
            Self::Checkout { branch } => GitOperation::Checkout {
                branch: valid(BranchName::new(branch))?,
            },
            Self::ForceCheckout { branch } => GitOperation::ForceCheckout {
                branch: valid(BranchName::new(branch))?,
            },
            Self::ResetHard { to } => GitOperation::ResetHard {
                to: valid(CommitRef::parse(to))?,
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum SafetyJson {
    None,
    Backup {
        plan_id: String,
        run_id: String,
        #[serde(default)]
        version_id: Option<String>,
    },
    Stash {
        stashed: bool,
    },
}

impl From<&SafetyCopy> for SafetyJson {
    fn from(s: &SafetyCopy) -> Self {
        match s {
            SafetyCopy::None => Self::None,
            SafetyCopy::Backup { plan, run, version } => Self::Backup {
                plan_id: plan.to_string(),
                run_id: run.to_string(),
                version_id: version.map(|v| v.to_string()),
            },
            SafetyCopy::Stash { stashed } => Self::Stash { stashed: *stashed },
        }
    }
}

impl SafetyJson {
    fn into_domain(self) -> Result<SafetyCopy, RepoError> {
        Ok(match self {
            Self::None => SafetyCopy::None,
            Self::Backup {
                plan_id,
                run_id,
                version_id,
            } => SafetyCopy::Backup {
                plan: parse(&plan_id)?,
                run: parse(&run_id)?,
                version: version_id.as_deref().map(parse).transpose()?,
            },
            Self::Stash { stashed } => SafetyCopy::Stash { stashed },
        })
    }
}

/// Every SourceControl event (`kind` = its name).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind")]
#[allow(clippy::enum_variant_names)] // the names of the domain events (`Git…`)
pub(crate) enum SourceControlEventJson {
    GitRepositoryDetected {
        repo_id: String,
        server_id: String,
        access: String,
        path: String,
        mode: String,
        occurred_at: String,
    },
    GitRepositoryAdded {
        repo_id: String,
        server_id: String,
        access: String,
        path: String,
        mode: String,
        occurred_at: String,
    },
    GitRepositoryRemoved {
        repo_id: String,
        server_id: String,
        path: String,
        occurred_at: String,
    },
    GitOperationPerformed {
        repo_id: String,
        server_id: String,
        path: String,
        operation: OperationJson,
        #[serde(default)]
        from_commit: Option<String>,
        #[serde(default)]
        to_commit: Option<String>,
        /// `None`: succeeded; otherwise the message of the failure.
        #[serde(default)]
        failure: Option<String>,
        safety: SafetyJson,
        occurred_at: String,
    },
}

impl From<&SourceControlEvent> for SourceControlEventJson {
    fn from(e: &SourceControlEvent) -> Self {
        use SourceControlEvent as E;
        match e {
            E::GitRepositoryDetected {
                repo_id,
                server_id,
                access,
                path,
                mode,
                occurred_at,
            } => Self::GitRepositoryDetected {
                repo_id: repo_id.to_string(),
                server_id: server_id.to_string(),
                access: access.as_str().to_owned(),
                path: path.to_string(),
                mode: mode_str(*mode).to_owned(),
                occurred_at: ts(*occurred_at),
            },
            E::GitRepositoryAdded {
                repo_id,
                server_id,
                access,
                path,
                mode,
                occurred_at,
            } => Self::GitRepositoryAdded {
                repo_id: repo_id.to_string(),
                server_id: server_id.to_string(),
                access: access.as_str().to_owned(),
                path: path.to_string(),
                mode: mode_str(*mode).to_owned(),
                occurred_at: ts(*occurred_at),
            },
            E::GitRepositoryRemoved {
                repo_id,
                server_id,
                path,
                occurred_at,
            } => Self::GitRepositoryRemoved {
                repo_id: repo_id.to_string(),
                server_id: server_id.to_string(),
                path: path.to_string(),
                occurred_at: ts(*occurred_at),
            },
            E::GitOperationPerformed {
                repo_id,
                server_id,
                path,
                operation,
                from_commit,
                to_commit,
                outcome,
                safety,
                occurred_at,
            } => Self::GitOperationPerformed {
                repo_id: repo_id.to_string(),
                server_id: server_id.to_string(),
                path: path.to_string(),
                operation: operation.into(),
                from_commit: from_commit.as_ref().map(ToString::to_string),
                to_commit: to_commit.as_ref().map(ToString::to_string),
                failure: match outcome {
                    OperationOutcome::Succeeded => None,
                    OperationOutcome::Failed { message } => Some(message.clone()),
                },
                safety: safety.into(),
                occurred_at: ts(*occurred_at),
            },
        }
    }
}

impl SourceControlEventJson {
    pub(crate) fn into_domain(self) -> Result<SourceControlEvent, RepoError> {
        use SourceControlEvent as E;
        let path = |raw: &str| valid(arka_domain::tasks::RemotePath::new(raw));
        let commit = |raw: Option<String>| raw.map(|c| valid(CommitId::new(c))).transpose();
        Ok(match self {
            Self::GitRepositoryDetected {
                repo_id,
                server_id,
                access,
                path: p,
                mode,
                occurred_at,
            } => E::GitRepositoryDetected {
                repo_id: parse(&repo_id)?,
                server_id: parse(&server_id)?,
                access: enums::access_kind(&access)?,
                path: path(&p)?,
                mode: mode_of(&mode)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::GitRepositoryAdded {
                repo_id,
                server_id,
                access,
                path: p,
                mode,
                occurred_at,
            } => E::GitRepositoryAdded {
                repo_id: parse(&repo_id)?,
                server_id: parse(&server_id)?,
                access: enums::access_kind(&access)?,
                path: path(&p)?,
                mode: mode_of(&mode)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::GitRepositoryRemoved {
                repo_id,
                server_id,
                path: p,
                occurred_at,
            } => E::GitRepositoryRemoved {
                repo_id: parse(&repo_id)?,
                server_id: parse(&server_id)?,
                path: path(&p)?,
                occurred_at: parse_ts(&occurred_at)?,
            },
            Self::GitOperationPerformed {
                repo_id,
                server_id,
                path: p,
                operation,
                from_commit,
                to_commit,
                failure,
                safety,
                occurred_at,
            } => E::GitOperationPerformed {
                repo_id: parse(&repo_id)?,
                server_id: parse(&server_id)?,
                path: path(&p)?,
                operation: operation.into_domain()?,
                from_commit: commit(from_commit)?,
                to_commit: commit(to_commit)?,
                outcome: match failure {
                    None => OperationOutcome::Succeeded,
                    Some(message) => OperationOutcome::Failed { message },
                },
                safety: safety.into_domain()?,
                occurred_at: parse_ts(&occurred_at)?,
            },
        })
    }
}
