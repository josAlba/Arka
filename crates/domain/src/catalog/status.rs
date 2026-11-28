//! Lifecycle state of a version.

use chrono::{DateTime, Utc};

use super::DeletionReason;

/// State of a [`super::BackupVersion`]. `Deleted` is final: the row stays as history.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum VersionStatus {
    Available,
    Missing,
    Corrupt,
    Deleted {
        reason: DeletionReason,
        at: DateTime<Utc>,
    },
}

impl VersionStatus {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Available => "available",
            Self::Missing => "missing",
            Self::Corrupt => "corrupt",
            Self::Deleted { .. } => "deleted",
        }
    }

    #[must_use]
    pub const fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }

    #[must_use]
    pub const fn is_deleted(&self) -> bool {
        matches!(self, Self::Deleted { .. })
    }
}
