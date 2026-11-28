//! SourceControl context (SDD §6.14): the Git repositories that live on the servers.
//!
//! The domain only remembers **where** a repository is and **how** it is reached
//! ([`GitRepository`], [`GitMode`]); its state (branch, changes, commits) is a live read. It
//! also guards the operations: names that can never be read as options, the impact of a
//! destructive operation and the confirmation typed by the user ([`GitOperation::authorize`]).
//!
//! The lane layout of the commit graph is presentation and lives in the UI
//! (`ui/src/features/git/model/lanes.ts`).

mod detection;
mod events;
mod operation;
mod repository;
mod values;

pub use detection::{DETECTION_DEPTH, TYPICAL_ROOTS, detection_roots, work_tree_of};
pub use events::SourceControlEvent;
pub use operation::{
    Authorization, GitOperation, LostCommit, OperationImpact, OperationOutcome, SafetyCopy,
};
pub use repository::{GitRepository, GitRepositoryParts, is_within};
pub use values::{BranchName, CommitId, CommitRef, GitMode, PullStrategy};
