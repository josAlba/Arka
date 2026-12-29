//! The copies of a version in its destinations (SDD §6.5, ADR-011 §3).

use arka_time::Timestamp;

use super::DeletionReason;
use crate::shared::{ByteSize, DestinationId, Sha256};
use crate::storage::KeyId;
use crate::tasks::TargetRole;

/// State of a copy of a version in one destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopyState {
    /// Not delivered yet: the destination was not available. The synchronizer delivers it
    /// from the copy of the primary.
    Pending,
    Available,
    /// The file is not in the destination.
    Missing,
    /// The file does not match its SHA-256.
    Corrupt,
    /// Cannot be delivered (FAT32 with more than 4 GB, credentials, quota…).
    Failed {
        code: String,
        message: String,
    },
    /// Final: the file was deleted (the entry stays as history).
    Deleted {
        reason: DeletionReason,
        at: Timestamp,
    },
}

/// Code of a copy that was still pending when its task was deleted: nobody will deliver it,
/// but its destination did nothing wrong (no alert, no failed delivery).
pub const PLAN_DELETED: &str = "PLAN_DELETED";

impl CopyState {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::Available => "available",
            Self::Missing => "missing",
            Self::Corrupt => "corrupt",
            Self::Failed { .. } => "failed",
            Self::Deleted { .. } => "deleted",
        }
    }

    #[must_use]
    pub const fn is_pending(&self) -> bool {
        matches!(self, Self::Pending)
    }

    #[must_use]
    pub const fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }

    #[must_use]
    pub const fn is_deleted(&self) -> bool {
        matches!(self, Self::Deleted { .. })
    }

    /// The version should be there and is not usable: it can be written again from another
    /// copy ("Reparar", SDD §10.8).
    #[must_use]
    pub const fn needs_repair(&self) -> bool {
        matches!(self, Self::Missing | Self::Corrupt | Self::Failed { .. })
    }

    /// A file of the version is (or should be) in the destination.
    #[must_use]
    pub const fn holds_file(&self) -> bool {
        matches!(self, Self::Available | Self::Missing | Self::Corrupt)
    }
}

/// The presence of a version in a destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionCopy {
    destination: DestinationId,
    role: TargetRole,
    state: CopyState,
    key: Option<KeyId>,
    stored_size: Option<ByteSize>,
    sha256: Option<Sha256>,
    stored_at: Option<Timestamp>,
    pending_since: Option<Timestamp>,
    last_verified_at: Option<Timestamp>,
    /// The clear content of this copy was checked against the SHA-256 of the version (a
    /// transfer that decoded and re-encoded it). Required to consider it transferred when
    /// its key differs from the source's: the stored hashes cannot be compared then.
    content_verified: bool,
}

/// Raw state of a [`VersionCopy`], used only by repositories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CopyParts {
    pub destination: DestinationId,
    pub role: TargetRole,
    pub state: CopyState,
    pub key: Option<KeyId>,
    pub stored_size: Option<ByteSize>,
    pub sha256: Option<Sha256>,
    pub stored_at: Option<Timestamp>,
    pub pending_since: Option<Timestamp>,
    pub last_verified_at: Option<Timestamp>,
    pub content_verified: bool,
}

impl VersionCopy {
    /// A copy written and checked now.
    #[must_use]
    pub const fn stored(
        destination: DestinationId,
        role: TargetRole,
        size: ByteSize,
        sha256: Sha256,
        now: Timestamp,
    ) -> Self {
        Self {
            destination,
            role,
            state: CopyState::Available,
            key: None,
            stored_size: Some(size),
            sha256: Some(sha256),
            stored_at: Some(now),
            pending_since: None,
            last_verified_at: Some(now),
            content_verified: false,
        }
    }

    #[must_use]
    pub fn restore(parts: CopyParts) -> Self {
        let CopyParts {
            destination,
            role,
            state,
            key,
            stored_size,
            sha256,
            stored_at,
            pending_since,
            last_verified_at,
            content_verified,
        } = parts;
        Self {
            destination,
            role,
            state,
            key,
            stored_size,
            sha256,
            stored_at,
            pending_since,
            last_verified_at,
            content_verified,
        }
    }

    pub(crate) fn empty(destination: DestinationId, role: TargetRole) -> Self {
        Self {
            destination,
            role,
            state: CopyState::Pending,
            key: None,
            stored_size: None,
            sha256: None,
            stored_at: None,
            pending_since: None,
            last_verified_at: None,
            content_verified: false,
        }
    }

    pub(crate) fn set_stored(&mut self, size: ByteSize, sha256: Sha256, now: Timestamp) {
        self.state = CopyState::Available;
        // The file stored is the clear one until `seal_copy` says otherwise: a copy that was
        // encrypted and is stored again in clear must forget the old key (`copy_file`).
        self.key = None;
        self.stored_size = Some(size);
        self.sha256 = Some(sha256);
        self.stored_at = Some(now);
        self.pending_since = None;
        self.last_verified_at = Some(now);
        // A file just stored has not been compared with the content of the version yet.
        self.content_verified = false;
    }

    /// The clear content of this copy matched the SHA-256 of the version (a transfer that
    /// decoded it and re-encoded it, or a verified read).
    pub(crate) fn set_content_verified(&mut self) {
        self.content_verified = true;
    }

    pub(crate) fn set_pending(&mut self, now: Timestamp) {
        self.state = CopyState::Pending;
        self.pending_since.get_or_insert(now);
    }

    pub(crate) fn set_state(&mut self, state: CopyState) {
        if !state.is_pending() {
            self.pending_since = None;
        }
        self.state = state;
    }

    pub(crate) fn set_key(&mut self, key: Option<KeyId>) {
        self.key = key;
    }

    pub(crate) fn set_role(&mut self, role: TargetRole) {
        self.role = role;
    }

    pub(crate) fn set_verified_at(&mut self, now: Timestamp) {
        self.last_verified_at = Some(now);
    }

    #[must_use]
    pub const fn destination(&self) -> DestinationId {
        self.destination
    }

    #[must_use]
    pub const fn role(&self) -> TargetRole {
        self.role
    }

    #[must_use]
    pub const fn is_primary(&self) -> bool {
        matches!(self.role, TargetRole::Primary)
    }

    #[must_use]
    pub const fn state(&self) -> &CopyState {
        &self.state
    }

    #[must_use]
    pub const fn key(&self) -> Option<&KeyId> {
        self.key.as_ref()
    }

    /// Its clear content was checked against the SHA-256 of the version.
    #[must_use]
    pub const fn content_verified(&self) -> bool {
        self.content_verified
    }

    /// The file in the destination is encrypted with `age` (`.zip.age`, SDD §16.1).
    #[must_use]
    pub const fn is_sealed(&self) -> bool {
        self.key.is_some()
    }

    #[must_use]
    pub const fn stored_size(&self) -> Option<ByteSize> {
        self.stored_size
    }

    #[must_use]
    pub const fn sha256(&self) -> Option<&Sha256> {
        self.sha256.as_ref()
    }

    #[must_use]
    pub const fn stored_at(&self) -> Option<Timestamp> {
        self.stored_at
    }

    /// Since when it waits for its destination (the 3-day alert, SDD §10.10).
    #[must_use]
    pub const fn pending_since(&self) -> Option<Timestamp> {
        self.pending_since
    }

    #[must_use]
    pub const fn last_verified_at(&self) -> Option<Timestamp> {
        self.last_verified_at
    }
}
