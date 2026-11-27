//! The operations Arka can run on a repository (Commands mode only) and the rules that guard
//! the destructive ones (SDD §6.14): an impact preview, the name of the branch typed by the
//! user and a safety backup.

use super::{BranchName, CommitId, CommitRef, PullStrategy};
use crate::shared::DomainError;

/// An operation on a repository of a server.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GitOperation {
    Fetch,
    Pull {
        strategy: PullStrategy,
    },
    Checkout {
        branch: BranchName,
    },
    /// `checkout -f`: local modifications of tracked files are lost.
    ForceCheckout {
        branch: BranchName,
    },
    /// `reset --hard`: local modifications and the commits after `to` leave the branch.
    ResetHard {
        to: CommitRef,
    },
}

impl GitOperation {
    /// Stable name (events, activity, IPC).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::Fetch => "fetch",
            Self::Pull { .. } => "pull",
            Self::Checkout { .. } => "checkout",
            Self::ForceCheckout { .. } => "force_checkout",
            Self::ResetHard { .. } => "reset_hard",
        }
    }

    /// The argument of the operation (branch, strategy or target), for the activity log.
    #[must_use]
    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Fetch => None,
            Self::Pull { strategy } => Some(strategy.as_str().to_owned()),
            Self::Checkout { branch } | Self::ForceCheckout { branch } => {
                Some(branch.as_str().to_owned())
            }
            Self::ResetHard { to } => Some(to.as_str().to_owned()),
        }
    }

    /// Destructive whatever the state of the working tree.
    #[must_use]
    pub const fn always_destructive(&self) -> bool {
        matches!(self, Self::ForceCheckout { .. } | Self::ResetHard { .. })
    }

    /// Destructive with this impact: force checkout and reset always; a plain checkout when
    /// the working tree has local changes (they would be carried over or block it).
    #[must_use]
    pub fn is_destructive(&self, impact: &OperationImpact) -> bool {
        self.always_destructive()
            || matches!(self, Self::Checkout { .. }) && impact.has_local_changes()
    }

    /// What the user must type to confirm it: the branch it lands on (checkout), or the
    /// current branch (reset; `HEAD` when detached).
    #[must_use]
    pub fn confirmation_word(&self, current: Option<&BranchName>) -> String {
        match self {
            Self::Checkout { branch } | Self::ForceCheckout { branch } => {
                branch.as_str().to_owned()
            }
            Self::Fetch | Self::Pull { .. } | Self::ResetHard { .. } => {
                current.map_or_else(|| "HEAD".to_owned(), |b| b.as_str().to_owned())
            }
        }
    }

    /// Checks the confirmation of a destructive operation. Non-destructive ones need none.
    pub fn authorize(
        &self,
        impact: &OperationImpact,
        current: Option<&BranchName>,
        typed: Option<&str>,
    ) -> Result<Authorization, DomainError> {
        if !self.is_destructive(impact) {
            return Ok(Authorization { destructive: false });
        }
        let word = self.confirmation_word(current);
        if typed.map(str::trim) == Some(word.as_str()) {
            Ok(Authorization { destructive: true })
        } else {
            Err(DomainError::GitOperationNotConfirmed(word))
        }
    }
}

/// The confirmation of an operation passed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Authorization {
    /// A safety backup is offered (and on by default).
    pub destructive: bool,
}

/// A commit that leaves the branch with `reset --hard`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LostCommit {
    pub id: CommitId,
    pub summary: String,
}

/// What an operation would change, computed before running it (`GitOperator::preview`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OperationImpact {
    /// Tracked files with local changes (lost by a force checkout or a reset).
    pub modified: Vec<String>,
    /// Untracked files (git keeps them; listed so the user knows).
    pub untracked: Vec<String>,
    /// Commits that would no longer be on the branch (reset), newest first.
    pub lost_commits: Vec<LostCommit>,
    /// More lost commits than listed.
    pub lost_commits_total: u32,
    /// The commit the operation lands on, when known.
    pub target: Option<CommitId>,
    /// Commits a pull would bring.
    pub incoming: u32,
}

impl OperationImpact {
    #[must_use]
    pub fn has_local_changes(&self) -> bool {
        !self.modified.is_empty() || !self.untracked.is_empty()
    }

    /// Something would be lost for good: modified files or commits.
    #[must_use]
    pub fn loses_work(&self) -> bool {
        !self.modified.is_empty() || self.lost_commits_total > 0
    }
}

/// How an operation ended (event `GitOperationPerformed`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OperationOutcome {
    Succeeded,
    Failed { message: String },
}

impl OperationOutcome {
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        matches!(self, Self::Succeeded)
    }
}

/// The safety copy taken before a destructive operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyCopy {
    /// None (not destructive, or the user turned it off).
    None,
    /// `RunPlanNow` of the file task that covers the repository.
    Backup {
        plan: crate::shared::PlanId,
        run: crate::shared::RunId,
        version: Option<crate::shared::VersionId>,
    },
    /// `git stash push --include-untracked` (no task covers the path).
    Stash { stashed: bool },
}

#[cfg(test)]
mod tests {
    use super::*;

    fn branch(name: &str) -> BranchName {
        BranchName::new(name).unwrap()
    }

    fn dirty() -> OperationImpact {
        OperationImpact {
            modified: vec!["index.php".into()],
            ..OperationImpact::default()
        }
    }

    #[test]
    fn only_some_operations_are_destructive() {
        let clean = OperationImpact::default();
        assert!(!GitOperation::Fetch.is_destructive(&dirty()));
        assert!(
            !GitOperation::Pull {
                strategy: PullStrategy::Rebase
            }
            .is_destructive(&dirty())
        );
        let checkout = GitOperation::Checkout {
            branch: branch("dev"),
        };
        assert!(!checkout.is_destructive(&clean));
        assert!(checkout.is_destructive(&dirty()));
        let force = GitOperation::ForceCheckout {
            branch: branch("dev"),
        };
        assert!(force.is_destructive(&clean));
        let reset = GitOperation::ResetHard {
            to: CommitRef::parse("abcdef1").unwrap(),
        };
        assert!(reset.is_destructive(&clean));
    }

    #[test]
    fn destructive_operations_need_the_typed_branch() {
        let main = branch("main");
        let reset = GitOperation::ResetHard {
            to: CommitRef::parse("origin/main").unwrap(),
        };
        let impact = OperationImpact::default();
        assert_eq!(
            reset.authorize(&impact, Some(&main), None),
            Err(DomainError::GitOperationNotConfirmed("main".into()))
        );
        assert!(reset.authorize(&impact, Some(&main), Some("mian")).is_err());
        assert_eq!(
            reset.authorize(&impact, Some(&main), Some(" main ")),
            Ok(Authorization { destructive: true })
        );
        assert_eq!(reset.confirmation_word(None), "HEAD");
        let force = GitOperation::ForceCheckout {
            branch: branch("release"),
        };
        assert_eq!(force.confirmation_word(Some(&main)), "release");
        assert_eq!(
            GitOperation::Fetch.authorize(&dirty(), Some(&main), None),
            Ok(Authorization { destructive: false })
        );
    }

    #[test]
    fn impact_tells_what_is_lost() {
        assert!(!OperationImpact::default().loses_work());
        assert!(dirty().loses_work());
        let untracked = OperationImpact {
            untracked: vec!["tmp.log".into()],
            ..OperationImpact::default()
        };
        assert!(untracked.has_local_changes());
        assert!(!untracked.loses_work());
        let commits = OperationImpact {
            lost_commits_total: 2,
            ..OperationImpact::default()
        };
        assert!(commits.loses_work());
    }

    #[test]
    fn names_and_details() {
        assert_eq!(GitOperation::Fetch.name(), "fetch");
        assert_eq!(GitOperation::Fetch.detail(), None);
        assert_eq!(
            GitOperation::Pull {
                strategy: PullStrategy::FastForwardOnly
            }
            .detail()
            .as_deref(),
            Some("ff_only")
        );
        assert_eq!(
            GitOperation::ResetHard {
                to: CommitRef::parse("abcdef12").unwrap()
            }
            .name(),
            "reset_hard"
        );
    }
}
