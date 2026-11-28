//! Domain events of a restore (SDD §6.12). They travel as [`crate::DomainEvent::Restore`].

use chrono::{DateTime, Utc};

use super::RestorePhase;
use crate::execution::RunError;
use crate::shared::{ByteSize, PlanId, RestoreId, RestoreItemId, RunId, ServerId, VersionId};

/// Something that happened to a restore job. Every variant carries `occurred_at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreEvent {
    RestoreQueued {
        restore_id: RestoreId,
        /// Servers written to (empty when every item goes to this computer).
        servers: Vec<ServerId>,
        items: u32,
        point_in_time: Option<DateTime<Utc>>,
        occurred_at: DateTime<Utc>,
    },
    RestoreStarted {
        restore_id: RestoreId,
        occurred_at: DateTime<Utc>,
    },
    RestoreItemStarted {
        restore_id: RestoreId,
        item_id: RestoreItemId,
        version_id: VersionId,
        server_id: Option<ServerId>,
        /// The plan that backs up the target resource (its line shows "Restaurando").
        plan_id: Option<PlanId>,
        occurred_at: DateTime<Utc>,
    },
    RestoreItemPhaseStarted {
        restore_id: RestoreId,
        item_id: RestoreItemId,
        phase: RestorePhase,
        occurred_at: DateTime<Utc>,
    },
    RestoreItemPhaseCompleted {
        restore_id: RestoreId,
        item_id: RestoreItemId,
        phase: RestorePhase,
        bytes: ByteSize,
        items: u64,
        occurred_at: DateTime<Utc>,
    },
    /// The safety backups finished and their versions are protected ("antes de restaurar").
    RestoreSafetyBackupTaken {
        restore_id: RestoreId,
        runs: Vec<RunId>,
        versions: Vec<VersionId>,
        occurred_at: DateTime<Utc>,
    },
    RestoreItemSucceeded {
        restore_id: RestoreId,
        item_id: RestoreItemId,
        server_id: Option<ServerId>,
        plan_id: Option<PlanId>,
        /// Rows (database) or files restored.
        items: u64,
        bytes: ByteSize,
        warnings: u32,
        occurred_at: DateTime<Utc>,
    },
    RestoreItemFailed {
        restore_id: RestoreId,
        item_id: RestoreItemId,
        server_id: Option<ServerId>,
        plan_id: Option<PlanId>,
        error: RunError,
        occurred_at: DateTime<Utc>,
    },
    RestoreSucceeded {
        restore_id: RestoreId,
        occurred_at: DateTime<Utc>,
    },
    RestorePartiallySucceeded {
        restore_id: RestoreId,
        succeeded: u32,
        failed: u32,
        occurred_at: DateTime<Utc>,
    },
    RestoreFailed {
        restore_id: RestoreId,
        /// The error of the first failed item.
        error: Option<RunError>,
        occurred_at: DateTime<Utc>,
    },
    RestoreCancelled {
        restore_id: RestoreId,
        occurred_at: DateTime<Utc>,
    },
}

impl RestoreEvent {
    #[must_use]
    pub const fn restore_id(&self) -> RestoreId {
        match self {
            Self::RestoreQueued { restore_id, .. }
            | Self::RestoreStarted { restore_id, .. }
            | Self::RestoreItemStarted { restore_id, .. }
            | Self::RestoreItemPhaseStarted { restore_id, .. }
            | Self::RestoreItemPhaseCompleted { restore_id, .. }
            | Self::RestoreSafetyBackupTaken { restore_id, .. }
            | Self::RestoreItemSucceeded { restore_id, .. }
            | Self::RestoreItemFailed { restore_id, .. }
            | Self::RestoreSucceeded { restore_id, .. }
            | Self::RestorePartiallySucceeded { restore_id, .. }
            | Self::RestoreFailed { restore_id, .. }
            | Self::RestoreCancelled { restore_id, .. } => *restore_id,
        }
    }

    #[must_use]
    pub const fn occurred_at(&self) -> DateTime<Utc> {
        match self {
            Self::RestoreQueued { occurred_at, .. }
            | Self::RestoreStarted { occurred_at, .. }
            | Self::RestoreItemStarted { occurred_at, .. }
            | Self::RestoreItemPhaseStarted { occurred_at, .. }
            | Self::RestoreItemPhaseCompleted { occurred_at, .. }
            | Self::RestoreSafetyBackupTaken { occurred_at, .. }
            | Self::RestoreItemSucceeded { occurred_at, .. }
            | Self::RestoreItemFailed { occurred_at, .. }
            | Self::RestoreSucceeded { occurred_at, .. }
            | Self::RestorePartiallySucceeded { occurred_at, .. }
            | Self::RestoreFailed { occurred_at, .. }
            | Self::RestoreCancelled { occurred_at, .. } => *occurred_at,
        }
    }

    /// Stable event type name (`event_type` of the outbox).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::RestoreQueued { .. } => "RestoreQueued",
            Self::RestoreStarted { .. } => "RestoreStarted",
            Self::RestoreItemStarted { .. } => "RestoreItemStarted",
            Self::RestoreItemPhaseStarted { .. } => "RestoreItemPhaseStarted",
            Self::RestoreItemPhaseCompleted { .. } => "RestoreItemPhaseCompleted",
            Self::RestoreSafetyBackupTaken { .. } => "RestoreSafetyBackupTaken",
            Self::RestoreItemSucceeded { .. } => "RestoreItemSucceeded",
            Self::RestoreItemFailed { .. } => "RestoreItemFailed",
            Self::RestoreSucceeded { .. } => "RestoreSucceeded",
            Self::RestorePartiallySucceeded { .. } => "RestorePartiallySucceeded",
            Self::RestoreFailed { .. } => "RestoreFailed",
            Self::RestoreCancelled { .. } => "RestoreCancelled",
        }
    }

    /// The job reached a final state.
    #[must_use]
    pub const fn is_terminal(&self) -> bool {
        matches!(
            self,
            Self::RestoreSucceeded { .. }
                | Self::RestorePartiallySucceeded { .. }
                | Self::RestoreFailed { .. }
                | Self::RestoreCancelled { .. }
        )
    }
}
