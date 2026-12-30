//! Catalog context: the registry of backup versions (SDD §6.5, §8.1).

mod contents;
mod copy;
mod dedup_stats;
mod deletion_reason;
mod repository_path;
mod status;
mod version;

pub use contents::{ContentsItem, ContentsSummary};
pub use copy::{CopyParts, CopyState, PLAN_DELETED, VersionCopy};
pub use dedup_stats::{DedupStats, DedupStatsParts};
pub use deletion_reason::{DeletionReason, RetentionRule};
pub use repository_path::{RepositoryPath, SEALED_SUFFIX};
pub use status::VersionStatus;
pub use version::{BackupVersion, NewVersion, VersionParts};
