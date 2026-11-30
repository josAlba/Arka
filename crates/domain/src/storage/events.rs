//! Events of the Storage context (SDD §6.5, §6.11): the destinations and the copies of the
//! versions in them.

use chrono::{DateTime, Utc};

use super::{
    DestinationKind, DestinationName, DestinationQuota, KeyId, SpeedDirection, SpeedOrigin,
    TransferMode,
};
use crate::catalog::DeletionReason;
use crate::shared::{
    BandwidthPolicy, ByteSize, DedupKeyId, DedupRepoId, DestinationId, PackId, PlanId, TransferId,
    VersionId,
};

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
    /// The maximum space of the destination changed (`None` = no maximum, SDD §6.11.3).
    DestinationQuotaChanged {
        destination_id: DestinationId,
        name: DestinationName,
        from: Option<DestinationQuota>,
        to: Option<DestinationQuota>,
        occurred_at: DateTime<Utc>,
    },
    /// The copies of Arka are over the maximum space (nothing more could be freed), or a
    /// copy did not fit with `StopAndWarn`.
    DestinationQuotaExceeded {
        destination_id: DestinationId,
        name: DestinationName,
        used: ByteSize,
        max: ByteSize,
        occurred_at: DateTime<Utc>,
    },
    /// Back under the maximum space.
    DestinationQuotaRestored {
        destination_id: DestinationId,
        name: DestinationName,
        used: ByteSize,
        max: ByteSize,
        occurred_at: DateTime<Utc>,
    },
    /// The destination encrypts its next copies with `age` (SDD §16.1).
    DestinationEncryptionEnabled {
        destination_id: DestinationId,
        name: DestinationName,
        key: KeyId,
        occurred_at: DateTime<Utc>,
    },
    /// The next copies go in clear; the encrypted ones stay as they are.
    DestinationEncryptionDisabled {
        destination_id: DestinationId,
        name: DestinationName,
        occurred_at: DateTime<Utc>,
    },
    /// The identity was sealed again with a new password (the versions are not touched).
    /// `with_recovery_key`: the old password was forgotten and the recovery key opened it.
    DestinationPasswordChanged {
        destination_id: DestinationId,
        name: DestinationName,
        with_recovery_key: bool,
        occurred_at: DateTime<Utc>,
    },
    /// A new identity encrypts the next copies; the previous ones keep theirs.
    DestinationKeyRotated {
        destination_id: DestinationId,
        name: DestinationName,
        from: KeyId,
        to: KeyId,
        occurred_at: DateTime<Utc>,
    },
    /// A measured transfer to or from the destination (SDD §6.11.1): an entry of its speed
    /// statistics (`rm_destination_stats`). Not an audit entry.
    DestinationSpeedMeasured {
        destination_id: DestinationId,
        direction: SpeedDirection,
        origin: SpeedOrigin,
        bytes: ByteSize,
        elapsed_ms: u64,
        /// How long opening the write (or the read) took, when known.
        open_ms: Option<u64>,
        occurred_at: DateTime<Utc>,
    },
    /// A transfer from `from` to `to` started (or was resumed) (SDD §6.11.2).
    DestinationTransferStarted {
        transfer_id: TransferId,
        from: DestinationId,
        to: DestinationId,
        from_name: DestinationName,
        to_name: DestinationName,
        mode: TransferMode,
        occurred_at: DateTime<Utc>,
    },
    DestinationTransferCompleted {
        transfer_id: TransferId,
        from: DestinationId,
        to: DestinationId,
        from_name: DestinationName,
        to_name: DestinationName,
        mode: TransferMode,
        copied: u32,
        skipped: u32,
        failed: u32,
        bytes: ByteSize,
        occurred_at: DateTime<Utc>,
    },
    /// `culprit`: the destination that caused it (its "Destino con error" alert opens).
    DestinationTransferFailed {
        transfer_id: TransferId,
        from: DestinationId,
        to: DestinationId,
        from_name: DestinationName,
        to_name: DestinationName,
        culprit: DestinationId,
        resumable: bool,
        reason: String,
        occurred_at: DateTime<Utc>,
    },
    DestinationTransferCancelled {
        transfer_id: TransferId,
        from: DestinationId,
        to: DestinationId,
        from_name: DestinationName,
        to_name: DestinationName,
        occurred_at: DateTime<Utc>,
    },
    /// The bandwidth limit of the destination changed (SDD §10.17, audit; `None` = no
    /// limit).
    DestinationBandwidthChanged {
        destination_id: DestinationId,
        name: DestinationName,
        from: Option<BandwidthPolicy>,
        to: Option<BandwidthPolicy>,
        occurred_at: DateTime<Utc>,
    },
    /// The first incremental write created the deduplicated repository of the destination
    /// (ADR-013): `repo.json` and, if it encrypts, `key.age` with the epoch `key`.
    DedupRepositoryInitialized {
        destination_id: DestinationId,
        name: DestinationName,
        repo_id: DedupRepoId,
        key: DedupKeyId,
        occurred_at: DateTime<Utc>,
    },
    /// A compaction freed the space of deleted versions (SDD §10.16, activity).
    DedupRepositoryPruned {
        destination_id: DestinationId,
        name: DestinationName,
        packs_deleted: u32,
        packs_repacked: u32,
        bytes_freed: ByteSize,
        bytes_rewritten: ByteSize,
        occurred_at: DateTime<Utc>,
    },
    /// Packs are missing or do not match their name (SDD §10.8, alert): the copies whose
    /// trees use their chunks are corrupt until repaired.
    DedupRepositoryDamaged {
        destination_id: DestinationId,
        name: DestinationName,
        packs: Vec<PackId>,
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
            | Self::DestinationQuotaChanged { occurred_at, .. }
            | Self::DestinationQuotaExceeded { occurred_at, .. }
            | Self::DestinationQuotaRestored { occurred_at, .. }
            | Self::DestinationEncryptionEnabled { occurred_at, .. }
            | Self::DestinationEncryptionDisabled { occurred_at, .. }
            | Self::DestinationPasswordChanged { occurred_at, .. }
            | Self::DestinationKeyRotated { occurred_at, .. }
            | Self::DestinationSpeedMeasured { occurred_at, .. }
            | Self::DestinationTransferStarted { occurred_at, .. }
            | Self::DestinationTransferCompleted { occurred_at, .. }
            | Self::DestinationTransferFailed { occurred_at, .. }
            | Self::DestinationTransferCancelled { occurred_at, .. }
            | Self::DestinationBandwidthChanged { occurred_at, .. }
            | Self::DedupRepositoryInitialized { occurred_at, .. }
            | Self::DedupRepositoryPruned { occurred_at, .. }
            | Self::DedupRepositoryDamaged { occurred_at, .. }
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
            Self::DestinationQuotaChanged { .. } => "DestinationQuotaChanged",
            Self::DestinationQuotaExceeded { .. } => "DestinationQuotaExceeded",
            Self::DestinationQuotaRestored { .. } => "DestinationQuotaRestored",
            Self::DestinationEncryptionEnabled { .. } => "DestinationEncryptionEnabled",
            Self::DestinationEncryptionDisabled { .. } => "DestinationEncryptionDisabled",
            Self::DestinationPasswordChanged { .. } => "DestinationPasswordChanged",
            Self::DestinationKeyRotated { .. } => "DestinationKeyRotated",
            Self::DestinationSpeedMeasured { .. } => "DestinationSpeedMeasured",
            Self::DestinationTransferStarted { .. } => "DestinationTransferStarted",
            Self::DestinationTransferCompleted { .. } => "DestinationTransferCompleted",
            Self::DestinationTransferFailed { .. } => "DestinationTransferFailed",
            Self::DestinationTransferCancelled { .. } => "DestinationTransferCancelled",
            Self::DestinationBandwidthChanged { .. } => "DestinationBandwidthChanged",
            Self::DedupRepositoryInitialized { .. } => "DedupRepositoryInitialized",
            Self::DedupRepositoryPruned { .. } => "DedupRepositoryPruned",
            Self::DedupRepositoryDamaged { .. } => "DedupRepositoryDamaged",
            Self::VersionCopyStored { .. } => "VersionCopyStored",
            Self::VersionCopyPending { .. } => "VersionCopyPending",
            Self::VersionCopyFailed { .. } => "VersionCopyFailed",
            Self::VersionCopyDeleted { .. } => "VersionCopyDeleted",
        }
    }

    /// The destination the event is about (the source of a transfer, or the one that made
    /// it fail).
    #[must_use]
    pub const fn destination_id(&self) -> DestinationId {
        match self {
            Self::DestinationTransferStarted { from, .. }
            | Self::DestinationTransferCompleted { from, .. }
            | Self::DestinationTransferCancelled { from, .. } => *from,
            Self::DestinationTransferFailed { culprit, .. } => *culprit,
            Self::DestinationAdded { destination_id, .. }
            | Self::DestinationUpdated { destination_id, .. }
            | Self::DestinationRemoved { destination_id, .. }
            | Self::DestinationConnected { destination_id, .. }
            | Self::DestinationDisconnected { destination_id, .. }
            | Self::DestinationError { destination_id, .. }
            | Self::DestinationQuotaChanged { destination_id, .. }
            | Self::DestinationQuotaExceeded { destination_id, .. }
            | Self::DestinationQuotaRestored { destination_id, .. }
            | Self::DestinationEncryptionEnabled { destination_id, .. }
            | Self::DestinationEncryptionDisabled { destination_id, .. }
            | Self::DestinationPasswordChanged { destination_id, .. }
            | Self::DestinationKeyRotated { destination_id, .. }
            | Self::DestinationSpeedMeasured { destination_id, .. }
            | Self::DestinationBandwidthChanged { destination_id, .. }
            | Self::DedupRepositoryInitialized { destination_id, .. }
            | Self::DedupRepositoryPruned { destination_id, .. }
            | Self::DedupRepositoryDamaged { destination_id, .. }
            | Self::VersionCopyStored { destination_id, .. }
            | Self::VersionCopyPending { destination_id, .. }
            | Self::VersionCopyFailed { destination_id, .. }
            | Self::VersionCopyDeleted { destination_id, .. } => *destination_id,
        }
    }

    /// The other destination of a transfer event (the new one), if any.
    #[must_use]
    pub const fn transfer_target(&self) -> Option<DestinationId> {
        match self {
            Self::DestinationTransferStarted { to, .. }
            | Self::DestinationTransferCompleted { to, .. }
            | Self::DestinationTransferFailed { to, .. }
            | Self::DestinationTransferCancelled { to, .. } => Some(*to),
            _ => None,
        }
    }
}
