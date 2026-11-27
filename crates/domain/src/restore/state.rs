//! States of a restore job and of its items.

use std::fmt;

use super::RestorePhase;
use crate::execution::RunError;

/// State of a [`super::RestoreJob`] (SDD §6.12).
///
/// ```text
/// Queued ──start──▶ Running ──finish──▶ Succeeded | PartiallySucceeded | Failed | Cancelled
///   └──cancel──▶ Cancelled
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RestoreState {
    Queued,
    Running,
    Succeeded,
    /// Some items succeeded and some failed.
    PartiallySucceeded,
    Failed,
    Cancelled,
}

impl RestoreState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Succeeded => "succeeded",
            Self::PartiallySucceeded => "partially_succeeded",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running)
    }
}

impl fmt::Display for RestoreState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// State of a [`super::RestoreItem`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ItemState {
    Pending,
    Running(RestorePhase),
    Succeeded,
    Failed(RunError),
    /// Not executed: the job ended (was cancelled) before reaching it.
    Skipped,
    /// Interrupted by a cancellation while running.
    Cancelled,
}

impl ItemState {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Running(_) => "running",
            Self::Succeeded => "succeeded",
            Self::Failed(_) => "failed",
            Self::Skipped => "skipped",
            Self::Cancelled => "cancelled",
        }
    }

    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        !matches!(self, Self::Pending | Self::Running(_))
    }
}
