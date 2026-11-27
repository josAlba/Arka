//! Why a run was launched.

use chrono::{DateTime, Utc};

use crate::shared::RunId;

/// What launched a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunTrigger {
    Manual,
    Scheduled {
        fire_time: DateTime<Utc>,
    },
    /// Manual retry of a previous failed run (`RetryRun` command).
    Retry {
        of: RunId,
    },
}

impl RunTrigger {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Scheduled { .. } => "scheduled",
            Self::Retry { .. } => "retry",
        }
    }
}
