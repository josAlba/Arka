//! Events of the Storage context (SDD §6.5, §6.11): the destinations and the copies of the
//! versions in them.

use chrono::{DateTime, Utc};

use super::{DestinationKind, DestinationName};
use crate::catalog::DeletionReason;
use crate::shared::{ByteSize, DestinationId, PlanId, VersionId};

/// Something that happened to a destination or to a copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StorageEvent {
    DestinationAdded {
        destination_id: DestinationId,
        name: DestinationName,
        kind: DestinationKind,
        occurred_at: DateTime<Utc>,
    },
    /// Name, kind (corrected by the user) or location changed.
    DestinationUpdated {
        destination_id: DestinationId,
        name: DestinationName,
        kind: DestinationKind,
        occurred_at: DateTime<Utc>,
    },
    DestinationRemoved {
        destination_id: DestinationId,
        name: DestinationName,
        occurred_at: DateTime<Utc>,
    },
    /// The volume was mounted or the remote destination answers again.
    DestinationConnected {
        destination_id: DestinationId,
        name: DestinationName,
        kind: DestinationKind,
        occurred_at: DateTime<Utc>,
    },
    /// The volume was unmounted or the remote destination does not answer.
    DestinationDisconnected {
        destination_id: DestinationId,
        name: DestinationName,
        kind: DestinationKind,
        occurred_at: DateTime<Utc>,
    },
    /// The destination answers but cannot be used: credentials rejected, read-only, quota
    /// full, changed fingerprint… (`code` is stable, `message` is actionable Spanish).
    DestinationError {
        destination_id: DestinationId,
        name: DestinationName,
        kind: DestinationKind,
        code: String,
        message: String,
        occurred_at: DateTime<Utc>,
    },
    /// A copy of a version was written and checked in a destination.
    VersionCopyStored {
        version_id: VersionId,
        plan_id: PlanId,
        destination_id: DestinationId,
        stored_size: ByteSize,
        occurred_at: DateTime<Utc>,
    },
    /// The destination was not available: the copy waits for it (the synchronizer delivers it).
    VersionCopyPending {
        version_id: VersionId,
        plan_id: PlanId,
        destination_id: DestinationId,
        occurred_at: DateTime<Utc>,
    },
    /// The copy cannot be delivered (FAT32 with more than 4 GB, credentials…).
    VersionCopyFailed {
        version_id: VersionId,
        plan_id: PlanId,
        destination_id: DestinationId,
        code: String,
        message: String,
        occurred_at: DateTime<Utc>,
    },
    /// The file of a copy was deleted (retention of that destination, or by hand).
    VersionCopyDeleted {
        version_id: VersionId,
        plan_id: PlanId,
        destination_id: DestinationId,
        reason: DeletionReason,
        occurred_at: DateTime<Utc>,
    },
}

impl StorageEvent {
    #[must_use]
    pub const fn occurred_at(&self) -> DateTime<Utc> {
        match self {
            Self::DestinationAdded { occurred_at, .. }
            | Self::DestinationUpdated { occurred_at, .. }
            | Self::DestinationRemoved { occurred_at, .. }
            | Self::DestinationConnected { occurred_at, .. }
            | Self::DestinationDisconnected { occurred_at, .. }
            | Self::DestinationError { occurred_at, .. }
            | Self::VersionCopyStored { occurred_at, .. }
            | Self::VersionCopyPending { occurred_at, .. }
            | Self::VersionCopyFailed { occurred_at, .. }
            | Self::VersionCopyDeleted { occurred_at, .. } => *occurred_at,
        }
    }

    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::DestinationAdded { .. } => "DestinationAdded",
            Self::DestinationUpdated { .. } => "DestinationUpdated",
            Self::DestinationRemoved { .. } => "DestinationRemoved",
            Self::DestinationConnected { .. } => "DestinationConnected",
            Self::DestinationDisconnected { .. } => "DestinationDisconnected",
            Self::DestinationError { .. } => "DestinationError",
            Self::VersionCopyStored { .. } => "VersionCopyStored",
            Self::VersionCopyPending { .. } => "VersionCopyPending",
            Self::VersionCopyFailed { .. } => "VersionCopyFailed",
            Self::VersionCopyDeleted { .. } => "VersionCopyDeleted",
        }
    }

    /// The destination the event is about.
    #[must_use]
    pub const fn destination_id(&self) -> DestinationId {
        match self {
            Self::DestinationAdded { destination_id, .. }
            | Self::DestinationUpdated { destination_id, .. }
            | Self::DestinationRemoved { destination_id, .. }
            | Self::DestinationConnected { destination_id, .. }
            | Self::DestinationDisconnected { destination_id, .. }
            | Self::DestinationError { destination_id, .. }
            | Self::VersionCopyStored { destination_id, .. }
            | Self::VersionCopyPending { destination_id, .. }
            | Self::VersionCopyFailed { destination_id, .. }
            | Self::VersionCopyDeleted { destination_id, .. } => *destination_id,
        }
    }
}
