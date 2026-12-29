//! `BackupVersion` aggregate (SDD §6.5).

use arka_time::Timestamp;

use super::{
    ContentsSummary, CopyState, DedupStats, DeletionReason, RepositoryPath, VersionCopy,
    VersionStatus,
};
use crate::shared::{
    ByteSize, DestinationId, DomainError, DomainEvent, PlanId, RunId, ServerId, Sha256,
    VersionFormat, VersionId,
};
use crate::storage::{KeyId, StorageEvent, THIS_MAC_DESTINATION};
use crate::tasks::{SourceKind, TargetRole};

/// One entry of the registry of copies: a verified `.zip`, with one copy per destination of
/// its plan (SDD §6.5). Every copy lives at the same repository path in its destination.
///
/// Invariants: a pinned version cannot be deleted (by retention or by hand, in any
/// destination) without unpinning it first; `Deleted` is final (the entry stays as history,
/// only the files go) and only happens once every copy is deleted; the copy of the primary is
/// never deleted while another copy is `Pending` (it is their source). `status` summarises
/// the copies: `Available` if any copy is available, else `Corrupt` if any is corrupt, else
/// `Missing`.
///
/// A deduplicated version (ADR-013) carries its [`DedupStats`]: its `file` is its tree, its
/// `original_size` is the logical size and its `stored_size` what it added to the primary.
/// Its format is [`VersionFormat::Dedup`] exactly when it has statistics.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupVersion {
    id: VersionId,
    plan: PlanId,
    server: ServerId,
    run: RunId,
    kind: SourceKind,
    created_at: Timestamp,
    file: RepositoryPath,
    original_size: ByteSize,
    stored_size: ByteSize,
    sha256: Sha256,
    contents: ContentsSummary,
    warnings: u32,
    pinned: bool,
    status: VersionStatus,
    last_verified_at: Option<Timestamp>,
    copies: Vec<VersionCopy>,
    /// `Some` for a deduplicated version (its format is `Dedup`).
    dedup: Option<DedupStats>,
    /// Optimistic-concurrency version: `0` for a version not saved yet; the repository
    /// stores `version + 1` on every save (SDD §6.5).
    version: u64,
    events: Vec<DomainEvent>,
}

/// Input of [`BackupVersion::record`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewVersion {
    pub id: VersionId,
    pub plan: PlanId,
    pub server: ServerId,
    pub run: RunId,
    pub kind: SourceKind,
    pub created_at: Timestamp,
    pub file: RepositoryPath,
    pub original_size: ByteSize,
    pub stored_size: ByteSize,
    pub sha256: Sha256,
    pub contents: ContentsSummary,
    /// Files that changed or vanished during the copy (version "with warnings").
    pub warnings: u32,
    /// The statistics of a deduplicated version (`None`: a zip). With them, the
    /// `original_size` and `stored_size` of the version are taken from them.
    pub dedup: Option<DedupStats>,
}

/// Raw state of a [`BackupVersion`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionParts {
    pub id: VersionId,
    pub plan: PlanId,
    pub server: ServerId,
    pub run: RunId,
    pub kind: SourceKind,
    pub created_at: Timestamp,
    pub file: RepositoryPath,
    pub original_size: ByteSize,
    pub stored_size: ByteSize,
    pub sha256: Sha256,
    pub contents: ContentsSummary,
    pub warnings: u32,
    pub pinned: bool,
    pub status: VersionStatus,
    pub last_verified_at: Option<Timestamp>,
    pub copies: Vec<VersionCopy>,
    pub dedup: Option<DedupStats>,
    pub version: u64,
}

impl BackupVersion {
    /// Records a verified version as `Available` (verified at `created_at`), with its only
    /// copy in *Este Mac*. Emits `VersionRecorded`.
    #[must_use]
    pub fn record(new: NewVersion, now: Timestamp) -> Self {
        let mut version = Self::record_bare(new, now);
        version.copies = vec![VersionCopy::stored(
            THIS_MAC_DESTINATION,
            TargetRole::Primary,
            version.stored_size,
            version.sha256.clone(),
            version.created_at,
        )];
        version
    }

    /// Records a version delivered to the primary destination of its plan (`Storing`), with
    /// the size and SHA-256 of the file as it is there. The copies are added with
    /// [`Self::copy_stored`], [`Self::copy_pending`] and [`Self::copy_failed`]. Emits
    /// `VersionRecorded` and `VersionCopyStored`.
    #[must_use]
    pub fn record_delivered(
        new: NewVersion,
        primary: DestinationId,
        stored: (ByteSize, Sha256),
        now: Timestamp,
    ) -> Self {
        let mut version = Self::record_bare(new, now);
        let (size, sha256) = stored;
        version.copies = vec![VersionCopy::stored(
            primary,
            TargetRole::Primary,
            size,
            sha256,
            now,
        )];
        version.push_copy(StorageEvent::VersionCopyStored {
            version_id: version.id,
            plan_id: version.plan,
            destination_id: primary,
            stored_size: size,
            occurred_at: now,
        });
        version
    }

    fn record_bare(new: NewVersion, now: Timestamp) -> Self {
        let NewVersion {
            id,
            plan,
            server,
            run,
            kind,
            created_at,
            file,
            original_size,
            stored_size,
            sha256,
            contents,
            warnings,
            dedup,
        } = new;
        let (original_size, stored_size) =
            dedup.as_ref().map_or((original_size, stored_size), |d| {
                (d.logical_bytes(), d.new_stored_bytes())
            });
        let mut version = Self {
            id,
            plan,
            server,
            run,
            kind,
            created_at,
            file,
            original_size,
            stored_size,
            sha256,
            contents,
            warnings,
            pinned: false,
            status: VersionStatus::Available,
            last_verified_at: Some(created_at),
            copies: Vec::new(),
            dedup,
            version: 0,
            events: Vec::new(),
        };
        version.events.push(DomainEvent::VersionRecorded {
            version_id: id,
            plan_id: plan,
            server_id: server,
            run_id: run,
            file: version.file.clone(),
            stored_size,
            format: version.format(),
            dedup,
            occurred_at: now,
        });
        version
    }

    /// Rehydrates a version from storage. **Only for repositories**: emits no events and
    /// does not re-validate invariants.
    #[must_use]
    pub fn restore(parts: VersionParts) -> Self {
        let VersionParts {
            id,
            plan,
            server,
            run,
            kind,
            created_at,
            file,
            original_size,
            stored_size,
            sha256,
            contents,
            warnings,
            pinned,
            status,
            last_verified_at,
            copies,
            dedup,
            version,
        } = parts;
        Self {
            id,
            plan,
            server,
            run,
            kind,
            created_at,
            file,
            original_size,
            stored_size,
            sha256,
            contents,
            warnings,
            pinned,
            status,
            last_verified_at,
            copies,
            dedup,
            version,
            events: Vec::new(),
        }
    }

    /// Protects the version from retention and manual deletion. Emits `VersionPinned`.
    pub fn pin(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        if !self.pinned {
            self.pinned = true;
            self.events.push(DomainEvent::VersionPinned {
                version_id: self.id,
                plan_id: self.plan,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Emits `VersionUnpinned`.
    pub fn unpin(&mut self, now: Timestamp) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        if self.pinned {
            self.pinned = false;
            self.events.push(DomainEvent::VersionUnpinned {
                version_id: self.id,
                plan_id: self.plan,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Marks the version `Deleted` (the caller removes the file). Fails if pinned or already
    /// deleted. Emits `VersionDeleted`.
    pub fn delete(&mut self, reason: DeletionReason, now: Timestamp) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        if self.pinned {
            return Err(DomainError::VersionPinned);
        }
        let live: Vec<DestinationId> = self
            .copies
            .iter()
            .filter(|c| !c.state().is_deleted())
            .map(VersionCopy::destination)
            .collect();
        for destination in live {
            self.mark_copy_deleted(destination, reason, now);
        }
        self.finish_deletion(reason, now);
        Ok(())
    }

    /// Deletes the copy of one destination (its retention, SDD §7.4): fails if the version
    /// is pinned, if there is no live copy there, or if it is the copy of the primary and
    /// another copy is still pending. When it was the last copy the version is `Deleted`.
    /// Emits `VersionCopyDeleted` (and `VersionDeleted`).
    pub fn delete_copy(
        &mut self,
        destination: DestinationId,
        reason: DeletionReason,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        if self.pinned {
            return Err(DomainError::VersionPinned);
        }
        let copy = self
            .copy(destination)
            .filter(|c| !c.state().is_deleted())
            .ok_or(DomainError::CopyNotFound)?;
        if (copy.is_primary() && self.has_pending_copies()) || self.is_only_source(destination) {
            return Err(DomainError::PrimaryHasPendingCopies);
        }
        self.mark_copy_deleted(destination, reason, now);
        if self.copies.iter().all(|c| c.state().is_deleted()) {
            self.finish_deletion(reason, now);
        } else {
            self.summarize(now);
        }
        Ok(())
    }

    fn mark_copy_deleted(
        &mut self,
        destination: DestinationId,
        reason: DeletionReason,
        now: Timestamp,
    ) {
        if let Some(copy) = self.copy_mut(destination) {
            copy.set_state(CopyState::Deleted { reason, at: now });
            self.push_copy(StorageEvent::VersionCopyDeleted {
                version_id: self.id,
                plan_id: self.plan,
                destination_id: destination,
                reason,
                occurred_at: now,
            });
        }
    }

    fn finish_deletion(&mut self, reason: DeletionReason, now: Timestamp) {
        self.status = VersionStatus::Deleted { reason, at: now };
        self.events.push(DomainEvent::VersionDeleted {
            version_id: self.id,
            plan_id: self.plan,
            reason,
            occurred_at: now,
        });
    }

    /// The copy of `destination` was written and checked. Emits `VersionCopyStored`.
    pub fn copy_stored(
        &mut self,
        destination: DestinationId,
        role: TargetRole,
        stored: (ByteSize, Sha256),
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        let (size, sha256) = stored;
        let status = self.status;
        let copy = self.copy_entry(destination, role);
        // A copy that had been stored before was lost and is written again (a repair).
        let repaired = copy.state().is_pending() && copy.stored_at().is_some();
        copy.set_stored(size, sha256, now);
        self.push_copy(StorageEvent::VersionCopyStored {
            version_id: self.id,
            plan_id: self.plan,
            destination_id: destination,
            stored_size: size,
            occurred_at: now,
        });
        self.summarize(now);
        if repaired && self.status == status {
            self.copy_check_changed(&CopyState::Available, now);
        }
        Ok(())
    }

    /// The copy of `destination` is missing, damaged or could not be delivered, and must be
    /// written again ("Reparar", SDD §10.8): it waits for the synchronizer like any pending
    /// copy. Fails when it is in another state, or when no other destination has the version
    /// available (there is nothing to write it from: the copy keeps saying what is wrong).
    /// It keeps its key until then: it names the damaged file to replace. Emits
    /// `VersionCopyPending`.
    pub fn request_redelivery(
        &mut self,
        destination: DestinationId,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        let has_source = self
            .copies
            .iter()
            .any(|c| c.destination() != destination && c.state().is_available());
        let copy = self
            .copy_mut(destination)
            .ok_or(DomainError::CopyNotFound)?;
        if !copy.state().needs_repair() {
            return Err(DomainError::InvalidTransition {
                from: copy.state().as_str(),
                action: "write the copy again",
            });
        }
        if !has_source {
            return Err(DomainError::CopyNotFound);
        }
        copy.set_pending(now);
        self.push_copy(StorageEvent::VersionCopyPending {
            version_id: self.id,
            plan_id: self.plan,
            destination_id: destination,
            occurred_at: now,
        });
        self.summarize(now);
        Ok(())
    }

    /// The copy of `destination` is the only available one while others are pending: they
    /// can only be written from it, so neither the retention nor the maximum space may
    /// delete it (SDD §7.4), whatever its role.
    #[must_use]
    pub fn is_only_source(&self, destination: DestinationId) -> bool {
        self.has_pending_copies()
            && self
                .copy(destination)
                .is_some_and(|c| c.state().is_available())
            && !self
                .copies
                .iter()
                .any(|c| c.destination() != destination && c.state().is_available())
    }

    /// A transfer (SDD §6.11.2) copied the file of `from` to `to` and checked it there:
    /// records the copy of `to` (with its role if it already had one, else as a plain copy).
    /// Fails if `from` holds no available copy or if the SHA-256 stored in `to` is not the
    /// one of the copy of `from` (the transfer skips that version and never releases it).
    /// Emits `VersionCopyStored`.
    pub fn copy_transferred(
        &mut self,
        from: DestinationId,
        to: DestinationId,
        stored: (ByteSize, Sha256),
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        let expected = self
            .copy(from)
            .filter(|c| c.state().is_available())
            .map(|c| c.sha256().cloned().unwrap_or_else(|| self.sha256.clone()))
            .ok_or(DomainError::CopyNotFound)?;
        if stored.1 != expected {
            return Err(DomainError::CopyNotTransferred);
        }
        // The file travels as it is: an encrypted copy keeps its key.
        let key = self.copy(from).and_then(|c| c.key().cloned());
        let role = self.copy(to).map_or(TargetRole::Copy, VersionCopy::role);
        self.copy_stored(to, role, stored, now)?;
        self.seal_copy(to, key)
    }

    /// `to` holds an available copy of this version: the same file as the copy of `from`
    /// (same key and SHA-256), or one decoded and re-encoded with another key whose clear
    /// content was checked against the SHA-256 of the version ([`Self::copy_resealed`]). The
    /// copy of `from` may then be released by a transfer.
    #[must_use]
    pub fn is_transferred(&self, from: DestinationId, to: DestinationId) -> bool {
        let (Some(source), Some(target)) = (self.copy(from), self.copy(to)) else {
            return false;
        };
        if !target.state().is_available() {
            return false;
        }
        if source.key() != target.key() {
            // The stored hashes cannot be compared (different keys seal different bytes):
            // only a copy whose content was checked counts, or one in clear, whose SHA-256
            // is the one of the content.
            return target.content_verified()
                || (target.key().is_none() && target.sha256() == Some(&self.sha256));
        }
        let expected = source.sha256().unwrap_or(&self.sha256);
        target.sha256() == Some(expected)
    }

    /// The copy of `destination` is encrypted with `key` (`None`: in clear), SDD §16.1. Its
    /// file is [`Self::copy_file`] and its SHA-256 the one of the encrypted file.
    pub fn seal_copy(
        &mut self,
        destination: DestinationId,
        key: Option<KeyId>,
    ) -> Result<(), DomainError> {
        let copy = self
            .copy_mut(destination)
            .ok_or(DomainError::CopyNotFound)?;
        copy.set_key(key);
        Ok(())
    }

    /// [`Self::seal_copy`] of a file encrypted from content just checked against the SHA-256
    /// of the version (a run, the synchronizer): the copy counts as proof in a transfer.
    pub fn seal_checked_copy(
        &mut self,
        destination: DestinationId,
        key: Option<KeyId>,
    ) -> Result<(), DomainError> {
        self.seal_copy(destination, key)?;
        self.copy_mut(destination)
            .ok_or(DomainError::CopyNotFound)?
            .set_content_verified();
        Ok(())
    }

    /// The file of the copy of `destination`: the version file, or its `.age` sibling when
    /// that copy is encrypted.
    #[must_use]
    pub fn copy_file(&self, destination: DestinationId) -> RepositoryPath {
        if self.copy(destination).is_some_and(VersionCopy::is_sealed) {
            self.file.sealed()
        } else {
            self.file.clone()
        }
    }

    /// A transfer (SDD §6.11.2, §16.1) decrypted the copy of `from`, checked its **clear
    /// content** against `content` (the SHA-256 of the version) and encrypted it again for
    /// `to` with `key` (or stored it in clear with `None`). The keys must differ (the same
    /// key copies the file as it is: [`Self::copy_transferred`]). Emits
    /// `VersionCopyStored`.
    pub fn copy_resealed(
        &mut self,
        from: DestinationId,
        to: DestinationId,
        stored: (ByteSize, Sha256),
        content: &Sha256,
        key: Option<KeyId>,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        if content != &self.sha256 {
            return Err(DomainError::CopyNotTransferred);
        }
        let source_key = self
            .copy(from)
            .filter(|c| c.state().is_available())
            .ok_or(DomainError::CopyNotFound)?
            .key()
            .cloned();
        if source_key == key {
            return Err(DomainError::CopyNotTransferred);
        }
        let role = self.copy(to).map_or(TargetRole::Copy, VersionCopy::role);
        self.copy_stored(to, role, stored, now)?;
        self.seal_copy(to, key)?;
        self.copy_mut(to)
            .ok_or(DomainError::CopyNotFound)?
            .set_content_verified();
        Ok(())
    }

    /// The plan moved its primary from `from` to `to` (a transfer): when `to` holds the same
    /// file, its copy becomes the primary one (the source of the pending copies) and the copy
    /// of `from` a plain copy. Returns whether the roles changed.
    pub fn hand_over_primary(&mut self, from: DestinationId, to: DestinationId) -> bool {
        if self.status.is_deleted() || !self.is_transferred(from, to) {
            return false;
        }
        if !self.copy(from).is_some_and(VersionCopy::is_primary) {
            return false;
        }
        for copy in &mut self.copies {
            if copy.destination() == from {
                copy.set_role(TargetRole::Copy);
            } else if copy.destination() == to {
                copy.set_role(TargetRole::Primary);
            }
        }
        true
    }

    /// Releases the copy of `from` after a transfer (`Move`): only once the same file is
    /// verified in `to` ([`Self::is_transferred`]); pinned versions move too (they protect
    /// against the retention, not against a transfer), but the copy of the primary is never
    /// released while other copies are pending (hand it over first). Emits
    /// `VersionCopyDeleted` with `Transferred { to }`.
    pub fn release_transferred(
        &mut self,
        from: DestinationId,
        to: DestinationId,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        if !self.is_transferred(from, to) {
            return Err(DomainError::CopyNotTransferred);
        }
        let copy = self
            .copy(from)
            .filter(|c| !c.state().is_deleted())
            .ok_or(DomainError::CopyNotFound)?;
        if copy.is_primary() && self.has_pending_copies() {
            return Err(DomainError::PrimaryHasPendingCopies);
        }
        let reason = DeletionReason::Transferred { to };
        self.mark_copy_deleted(from, reason, now);
        self.summarize(now);
        Ok(())
    }

    /// The destination was not available: the copy waits (the synchronizer delivers it from
    /// the primary). Emits `VersionCopyPending` when it was not pending yet.
    pub fn copy_pending(
        &mut self,
        destination: DestinationId,
        role: TargetRole,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        let copy = self.copy_entry(destination, role);
        if copy.state().holds_file() {
            return Err(DomainError::InvalidTransition {
                from: "stored",
                action: "make a stored copy pending",
            });
        }
        let was_pending = copy.state().is_pending() && copy.pending_since().is_some();
        copy.set_pending(now);
        if !was_pending {
            self.push_copy(StorageEvent::VersionCopyPending {
                version_id: self.id,
                plan_id: self.plan,
                destination_id: destination,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// The copy cannot be delivered. Emits `VersionCopyFailed`.
    pub fn copy_failed(
        &mut self,
        destination: DestinationId,
        role: TargetRole,
        code: impl Into<String>,
        message: impl Into<String>,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        let (code, message) = (code.into(), message.into());
        let copy = self.copy_entry(destination, role);
        if copy.state().holds_file() {
            return Err(DomainError::InvalidTransition {
                from: "stored",
                action: "fail a stored copy",
            });
        }
        copy.set_state(CopyState::Failed {
            code: code.clone(),
            message: message.clone(),
        });
        self.push_copy(StorageEvent::VersionCopyFailed {
            version_id: self.id,
            plan_id: self.plan,
            destination_id: destination,
            code,
            message,
            occurred_at: now,
        });
        Ok(())
    }

    /// A verification of the copy of `destination` passed.
    pub fn mark_copy_verified(
        &mut self,
        destination: DestinationId,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.set_copy_check(destination, CopyState::Available, now)
    }

    /// The copy of `destination` does not match its SHA-256.
    pub fn mark_copy_corrupt(
        &mut self,
        destination: DestinationId,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.set_copy_check(destination, CopyState::Corrupt, now)
    }

    /// The file of the copy of `destination` is not there.
    pub fn mark_copy_missing(
        &mut self,
        destination: DestinationId,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.set_copy_check(destination, CopyState::Missing, now)
    }

    fn set_copy_check(
        &mut self,
        destination: DestinationId,
        state: CopyState,
        now: Timestamp,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        let copy = self
            .copy_mut(destination)
            .ok_or(DomainError::CopyNotFound)?;
        if !copy.state().holds_file() {
            return Err(DomainError::CopyNotFound);
        }
        let before = copy.state().clone();
        copy.set_state(state);
        if !matches!(copy.state(), CopyState::Missing) {
            copy.set_verified_at(now);
        }
        let after = copy.state().clone();
        let status = self.status;
        self.summarize(now);
        if self.status == status && before != after {
            // The version is still readable from another copy, but this one changed: said
            // anyway (the registry shows each copy and the alert names the version).
            self.copy_check_changed(&after, now);
        }
        Ok(())
    }

    /// The event of a copy whose state changed while the version's did not.
    fn copy_check_changed(&mut self, state: &CopyState, now: Timestamp) {
        let (version_id, plan_id) = (self.id, self.plan);
        let event = match state {
            CopyState::Corrupt => DomainEvent::VersionCorruptDetected {
                version_id,
                plan_id,
                occurred_at: now,
            },
            CopyState::Missing => DomainEvent::VersionMissingDetected {
                version_id,
                plan_id,
                occurred_at: now,
            },
            // Healthy again: only when no other copy is damaged (it resolves the alert).
            CopyState::Available
                if !self
                    .copies
                    .iter()
                    .any(|c| matches!(c.state(), CopyState::Corrupt | CopyState::Missing)) =>
            {
                DomainEvent::VersionVerified {
                    version_id,
                    plan_id,
                    occurred_at: now,
                }
            }
            _ => return,
        };
        self.events.push(event);
    }

    /// Recomputes `status` from the copies; emits `VersionVerified`, `VersionCorruptDetected`
    /// or `VersionMissingDetected` when it changes (like the verification of one copy).
    fn summarize(&mut self, now: Timestamp) {
        let live: Vec<&VersionCopy> = self
            .copies
            .iter()
            .filter(|c| !c.state().is_deleted())
            .collect();
        if live.is_empty() {
            return;
        }
        let next = if live.iter().any(|c| c.state().is_available()) {
            VersionStatus::Available
        } else if live.iter().any(|c| matches!(c.state(), CopyState::Corrupt)) {
            VersionStatus::Corrupt
        } else {
            VersionStatus::Missing
        };
        if let Some(at) = live
            .iter()
            .filter(|c| c.state().is_available())
            .filter_map(|c| c.last_verified_at())
            .max()
        {
            self.last_verified_at = Some(at);
        }
        if next == self.status {
            return;
        }
        self.status = next;
        let (version_id, plan_id) = (self.id, self.plan);
        self.events.push(match next {
            VersionStatus::Available => DomainEvent::VersionVerified {
                version_id,
                plan_id,
                occurred_at: now,
            },
            VersionStatus::Corrupt => DomainEvent::VersionCorruptDetected {
                version_id,
                plan_id,
                occurred_at: now,
            },
            _ => DomainEvent::VersionMissingDetected {
                version_id,
                plan_id,
                occurred_at: now,
            },
        });
    }

    fn copy_entry(&mut self, destination: DestinationId, role: TargetRole) -> &mut VersionCopy {
        let index = match self
            .copies
            .iter()
            .position(|c| c.destination() == destination)
        {
            Some(index) => index,
            None => {
                self.copies.push(VersionCopy::empty(destination, role));
                self.copies.len() - 1
            }
        };
        &mut self.copies[index]
    }

    fn copy_mut(&mut self, destination: DestinationId) -> Option<&mut VersionCopy> {
        self.copies
            .iter_mut()
            .find(|c| c.destination() == destination)
    }

    fn push_copy(&mut self, event: StorageEvent) {
        self.events.push(DomainEvent::Storage(event));
    }

    /// How the version looks in one destination, for its retention (SDD §7.4): a copy of the
    /// version with the status and size of that copy, pinned if `protect` (the copy of the
    /// primary while other copies are pending). `None` if the destination holds no file of
    /// it (pending, failed or no copy).
    #[must_use]
    pub fn as_seen_in(&self, destination: DestinationId, protect: bool) -> Option<Self> {
        let copy = self.copy(destination)?;
        let status = match copy.state() {
            CopyState::Available => VersionStatus::Available,
            CopyState::Missing => VersionStatus::Missing,
            CopyState::Corrupt => VersionStatus::Corrupt,
            CopyState::Deleted { reason, at } => VersionStatus::Deleted {
                reason: *reason,
                at: *at,
            },
            CopyState::Pending | CopyState::Failed { .. } => return None,
        };
        let mut view = self.clone();
        view.events = Vec::new();
        view.status = status;
        view.stored_size = copy.stored_size().unwrap_or(self.stored_size);
        view.pinned = self.pinned || protect;
        Some(view)
    }

    /// A verification (CRC + SHA-256) passed: back to `Available`. Emits `VersionVerified`
    /// only when the status changes (a corrupt or missing version is fine again): the weekly
    /// re-hash of hundreds of intact versions must not flood the activity log.
    pub fn mark_verified(&mut self, now: Timestamp) -> Result<(), DomainError> {
        if let Some(primary) = self.home_copy() {
            return self.mark_copy_verified(primary, now);
        }
        self.ensure_not_deleted()?;
        self.last_verified_at = Some(now);
        if self.status != VersionStatus::Available {
            self.status = VersionStatus::Available;
            self.events.push(DomainEvent::VersionVerified {
                version_id: self.id,
                plan_id: self.plan,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// A verification failed. Emits `VersionCorruptDetected` when the status changes.
    pub fn mark_corrupt(&mut self, now: Timestamp) -> Result<(), DomainError> {
        if let Some(primary) = self.home_copy() {
            return self.mark_copy_corrupt(primary, now);
        }
        self.ensure_not_deleted()?;
        self.last_verified_at = Some(now);
        if self.status != VersionStatus::Corrupt {
            self.status = VersionStatus::Corrupt;
            self.events.push(DomainEvent::VersionCorruptDetected {
                version_id: self.id,
                plan_id: self.plan,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// The file is not in the repository. Emits `VersionMissingDetected` when the status
    /// changes.
    pub fn mark_missing(&mut self, now: Timestamp) -> Result<(), DomainError> {
        if let Some(primary) = self.home_copy() {
            return self.mark_copy_missing(primary, now);
        }
        self.ensure_not_deleted()?;
        if self.status != VersionStatus::Missing {
            self.status = VersionStatus::Missing;
            self.events.push(DomainEvent::VersionMissingDetected {
                version_id: self.id,
                plan_id: self.plan,
                occurred_at: now,
            });
        }
        Ok(())
    }

    /// Takes the pending domain events.
    pub fn pull_events(&mut self) -> Vec<DomainEvent> {
        std::mem::take(&mut self.events)
    }

    /// The copy the single-destination operations ([`Self::mark_verified`]…) act on: the
    /// primary's if it holds a file, else the first one that does.
    fn home_copy(&self) -> Option<DestinationId> {
        self.copies
            .iter()
            .filter(|c| c.state().holds_file())
            .min_by_key(|c| !c.is_primary())
            .map(VersionCopy::destination)
    }

    fn ensure_not_deleted(&self) -> Result<(), DomainError> {
        if self.status.is_deleted() {
            Err(DomainError::VersionDeleted)
        } else {
            Ok(())
        }
    }

    // --- Getters -------------------------------------------------------------------------

    #[must_use]
    pub const fn id(&self) -> VersionId {
        self.id
    }

    #[must_use]
    pub const fn plan_id(&self) -> PlanId {
        self.plan
    }

    #[must_use]
    pub const fn server_id(&self) -> ServerId {
        self.server
    }

    #[must_use]
    pub const fn run_id(&self) -> RunId {
        self.run
    }

    #[must_use]
    pub const fn kind(&self) -> SourceKind {
        self.kind
    }

    #[must_use]
    pub const fn created_at(&self) -> Timestamp {
        self.created_at
    }

    #[must_use]
    pub const fn file(&self) -> &RepositoryPath {
        &self.file
    }

    #[must_use]
    pub const fn original_size(&self) -> ByteSize {
        self.original_size
    }

    #[must_use]
    pub const fn stored_size(&self) -> ByteSize {
        self.stored_size
    }

    #[must_use]
    pub const fn sha256(&self) -> &Sha256 {
        &self.sha256
    }

    #[must_use]
    pub const fn contents(&self) -> &ContentsSummary {
        &self.contents
    }

    #[must_use]
    pub const fn format(&self) -> VersionFormat {
        if self.dedup.is_some() {
            VersionFormat::Dedup
        } else {
            VersionFormat::Zip
        }
    }

    /// The statistics of a deduplicated version.
    #[must_use]
    pub const fn dedup(&self) -> Option<&DedupStats> {
        self.dedup.as_ref()
    }

    #[must_use]
    pub const fn warnings(&self) -> u32 {
        self.warnings
    }

    #[must_use]
    pub const fn is_pinned(&self) -> bool {
        self.pinned
    }

    /// Optimistic-concurrency version (`0`: never saved).
    #[must_use]
    pub const fn version(&self) -> u64 {
        self.version
    }

    #[must_use]
    pub const fn status(&self) -> VersionStatus {
        self.status
    }

    #[must_use]
    pub const fn last_verified_at(&self) -> Option<Timestamp> {
        self.last_verified_at
    }

    /// One copy per destination of the plan (the primary first when the version was
    /// recorded).
    #[must_use]
    pub fn copies(&self) -> &[VersionCopy] {
        &self.copies
    }

    #[must_use]
    pub fn copy(&self, destination: DestinationId) -> Option<&VersionCopy> {
        self.copies.iter().find(|c| c.destination() == destination)
    }

    /// The copy of the primary destination (the source of the pending copies).
    #[must_use]
    pub fn primary_copy(&self) -> Option<&VersionCopy> {
        self.copies.iter().find(|c| c.is_primary())
    }

    #[must_use]
    pub fn has_pending_copies(&self) -> bool {
        self.copies.iter().any(|c| c.state().is_pending())
    }

    /// The destinations where the version can be read, the primary first.
    #[must_use]
    pub fn readable_in(&self) -> Vec<DestinationId> {
        let mut out: Vec<&VersionCopy> = self
            .copies
            .iter()
            .filter(|c| c.state().is_available())
            .collect();
        out.sort_by_key(|c| !c.is_primary());
        out.into_iter().map(VersionCopy::destination).collect()
    }
}

#[cfg(test)]
mod tests {
    use arka_time::SignedDuration;
    use pretty_assertions::assert_eq;

    use super::*;

    fn now() -> Timestamp {
        arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap()
    }

    fn version() -> BackupVersion {
        let mut v = BackupVersion::record(
            NewVersion {
                id: VersionId::new(),
                plan: PlanId::new(),
                server: ServerId::new(),
                run: RunId::new(),
                kind: SourceKind::Database,
                created_at: now(),
                file: RepositoryPath::new("web-01/db-shop/2026-11-26_031500.zip").unwrap(),
                original_size: ByteSize::new(1_381_000_000),
                stored_size: ByteSize::new(212_000_000),
                sha256: Sha256::new("a".repeat(64)).unwrap(),
                contents: ContentsSummary::Database {
                    tables: 42,
                    rows: 1_830_211,
                    excluded_data: vec!["logs".into()],
                    server_version: None,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: None,
            },
            now(),
        );
        assert_eq!(v.pull_events()[0].name(), "VersionRecorded");
        v
    }

    #[test]
    fn sealed_copies_and_transfers() {
        use crate::storage::THIS_MAC_DESTINATION as MAC;
        let usb = DestinationId::new();
        let nas = DestinationId::new();
        let mut v = version();
        let enc = Sha256::new("e".repeat(64)).unwrap();
        v.copy_stored(
            usb,
            TargetRole::Copy,
            (ByteSize::new(10), enc.clone()),
            now(),
        )
        .unwrap();
        assert_eq!(v.seal_copy(nas, None), Err(DomainError::CopyNotFound));
        let k1 = KeyId::new("k1").unwrap();
        v.seal_copy(usb, Some(k1.clone())).unwrap();
        assert!(v.copy(usb).unwrap().is_sealed());
        assert_eq!(
            v.copy_file(usb).as_str(),
            "web-01/db-shop/2026-11-26_031500.zip.age"
        );
        assert_eq!(v.copy_file(MAC), *v.file());
        // As it is: the key travels with the file.
        v.copy_transferred(usb, nas, (ByteSize::new(10), enc.clone()), now())
            .unwrap();
        assert_eq!(v.copy(nas).unwrap().key(), Some(&k1));
        assert!(v.is_transferred(usb, nas));
        // Re-sealed with the same key is refused; with another key (or in clear) it counts.
        let other = DestinationId::new();
        let content = v.sha256().clone();
        assert_eq!(
            v.copy_resealed(
                usb,
                other,
                (ByteSize::new(9), enc.clone()),
                &content,
                Some(k1),
                now()
            ),
            Err(DomainError::CopyNotTransferred)
        );
        let clear = Sha256::new("c".repeat(64)).unwrap();
        v.copy_resealed(usb, other, (ByteSize::new(9), clear), &content, None, now())
            .unwrap();
        assert!(!v.copy(other).unwrap().is_sealed());
        assert!(v.is_transferred(usb, other));
        v.release_transferred(usb, other, now()).unwrap();
    }

    #[test]
    fn a_resealed_copy_must_prove_its_content() {
        let usb = DestinationId::new();
        let nas = DestinationId::new();
        let mut v = version();
        let enc = Sha256::new("e".repeat(64)).unwrap();
        v.copy_stored(usb, TargetRole::Copy, (ByteSize::new(10), enc), now())
            .unwrap();
        v.seal_copy(usb, Some(KeyId::new("k1").unwrap())).unwrap();
        // A copy sealed with another key but recorded without checking its content is not
        // a transfer of this version.
        let stored = Sha256::new("c".repeat(64)).unwrap();
        v.copy_stored(
            nas,
            TargetRole::Copy,
            (ByteSize::new(9), stored.clone()),
            now(),
        )
        .unwrap();
        v.seal_copy(nas, Some(KeyId::new("k2").unwrap())).unwrap();
        assert!(!v.is_transferred(usb, nas));

        // Recording it with a content hash that is not the version's is refused.
        let wrong = Sha256::new("d".repeat(64)).unwrap();
        assert_eq!(
            v.copy_resealed(
                usb,
                nas,
                (ByteSize::new(9), stored.clone()),
                &wrong,
                Some(KeyId::new("k2").unwrap()),
                now()
            ),
            Err(DomainError::CopyNotTransferred)
        );
        assert!(!v.is_transferred(usb, nas));

        // With the content of the version it counts.
        let content = v.sha256().clone();
        v.copy_resealed(
            usb,
            nas,
            (ByteSize::new(9), stored),
            &content,
            Some(KeyId::new("k2").unwrap()),
            now(),
        )
        .unwrap();
        assert!(v.is_transferred(usb, nas));
    }

    #[test]
    fn a_copy_stored_again_in_clear_forgets_the_old_key() {
        let usb = DestinationId::new();
        let mut v = version();
        let enc = Sha256::new("e".repeat(64)).unwrap();
        v.copy_stored(
            usb,
            TargetRole::Copy,
            (ByteSize::new(10), enc.clone()),
            now(),
        )
        .unwrap();
        v.seal_copy(usb, Some(KeyId::new("k1").unwrap())).unwrap();
        assert!(v.copy(usb).unwrap().is_sealed());
        // Stored again by a destination that no longer encrypts: the file is the clear one.
        v.copy_stored(usb, TargetRole::Copy, (ByteSize::new(10), enc), now())
            .unwrap();
        assert!(!v.copy(usb).unwrap().is_sealed());
        assert_eq!(v.copy_file(usb), *v.file());
    }

    #[test]
    fn recorded_version_is_available() {
        let v = version();
        assert_eq!(v.status(), VersionStatus::Available);
        assert!(!v.is_pinned());
        assert_eq!(v.last_verified_at(), Some(now()));
    }

    #[test]
    fn pinned_version_cannot_be_deleted() {
        let mut v = version();
        v.pin(now()).unwrap();
        v.pin(now()).unwrap();
        assert_eq!(
            v.delete(DeletionReason::Manual, now()).unwrap_err(),
            DomainError::VersionPinned
        );
        assert_eq!(
            v.delete(DeletionReason::MissingOnDisk, now()).unwrap_err(),
            DomainError::VersionPinned
        );
        v.unpin(now()).unwrap();
        v.delete(DeletionReason::Manual, now()).unwrap();
        let names: Vec<_> = v.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            vec![
                "VersionPinned",
                "VersionUnpinned",
                "VersionCopyDeleted",
                "VersionDeleted"
            ]
        );
    }

    #[test]
    fn deleted_is_final() {
        let mut v = version();
        v.delete(DeletionReason::Manual, now()).unwrap();
        assert!(v.status().is_deleted());
        assert_eq!(
            v.delete(DeletionReason::Manual, now()).unwrap_err(),
            DomainError::VersionDeleted
        );
        assert_eq!(v.pin(now()).unwrap_err(), DomainError::VersionDeleted);
        assert_eq!(v.unpin(now()).unwrap_err(), DomainError::VersionDeleted);
        assert_eq!(
            v.mark_verified(now()).unwrap_err(),
            DomainError::VersionDeleted
        );
        assert_eq!(
            v.mark_corrupt(now()).unwrap_err(),
            DomainError::VersionDeleted
        );
        assert_eq!(
            v.mark_missing(now()).unwrap_err(),
            DomainError::VersionDeleted
        );
    }

    #[test]
    fn verification_status_changes() {
        let mut v = version();
        v.mark_corrupt(now()).unwrap();
        v.mark_corrupt(now()).unwrap();
        assert_eq!(v.status(), VersionStatus::Corrupt);
        v.mark_missing(now()).unwrap();
        assert_eq!(v.status(), VersionStatus::Missing);
        v.mark_verified(now()).unwrap();
        assert_eq!(v.status(), VersionStatus::Available);
        let names: Vec<_> = v.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            vec![
                "VersionCorruptDetected",
                "VersionMissingDetected",
                "VersionVerified"
            ]
        );
    }

    #[test]
    fn a_damaged_copy_is_said_even_when_another_one_keeps_the_version_available() {
        let mut v = version();
        let to = DestinationId::new();
        v.copy_transferred(
            THIS_MAC_DESTINATION,
            to,
            (ByteSize::new(212_000_000), sha('a')),
            now(),
        )
        .unwrap();
        v.pull_events();
        v.mark_copy_corrupt(THIS_MAC_DESTINATION, now()).unwrap();
        assert!(v.status().is_available(), "the other copy is fine");
        v.mark_copy_corrupt(THIS_MAC_DESTINATION, now()).unwrap();
        v.mark_copy_verified(to, now()).unwrap();
        v.mark_copy_verified(THIS_MAC_DESTINATION, now()).unwrap();
        let names: Vec<_> = v.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(names, vec!["VersionCorruptDetected", "VersionVerified"]);
    }

    #[test]
    fn a_lost_copy_is_written_again_only_while_another_one_is_available() {
        let mut v = version();
        let usb = DestinationId::new();
        v.copy_stored(
            usb,
            TargetRole::Copy,
            (ByteSize::new(212_000_000), sha('a')),
            now(),
        )
        .unwrap();
        assert!(
            v.request_redelivery(THIS_MAC_DESTINATION, now()).is_err(),
            "a sound copy is not written again"
        );
        v.mark_copy_missing(THIS_MAC_DESTINATION, now()).unwrap();
        v.pull_events();
        v.request_redelivery(THIS_MAC_DESTINATION, now()).unwrap();
        assert!(
            v.copy(THIS_MAC_DESTINATION)
                .is_some_and(|c| c.is_primary() && c.state().is_pending())
        );
        // The pen drive is now the only source: nothing may delete it meanwhile.
        assert!(v.is_only_source(usb));
        assert_eq!(
            v.delete_copy(usb, DeletionReason::Manual, now()),
            Err(DomainError::PrimaryHasPendingCopies)
        );
        v.copy_stored(
            THIS_MAC_DESTINATION,
            TargetRole::Copy,
            (ByteSize::new(212_000_000), sha('a')),
            now(),
        )
        .unwrap();
        assert!(
            v.copy(THIS_MAC_DESTINATION)
                .is_some_and(VersionCopy::is_primary),
            "it keeps its role"
        );
        assert!(!v.is_only_source(usb));
        let names: Vec<_> = v.pull_events().iter().map(DomainEvent::name).collect();
        assert_eq!(
            names,
            vec!["VersionCopyPending", "VersionCopyStored", "VersionVerified"],
            "the alert of the damaged version resolves once it is stored"
        );
        // Lost everywhere: there is nothing to write it from.
        v.mark_copy_missing(THIS_MAC_DESTINATION, now()).unwrap();
        v.mark_copy_corrupt(usb, now()).unwrap();
        assert!(v.request_redelivery(THIS_MAC_DESTINATION, now()).is_err());
        assert!(matches!(
            v.copy(THIS_MAC_DESTINATION).unwrap().state(),
            CopyState::Missing
        ));
    }

    #[test]
    fn verifying_an_intact_version_is_quiet() {
        let mut v = version();
        let later = now() + SignedDuration::from_hours(168);
        v.mark_verified(later).unwrap();
        assert_eq!(v.last_verified_at(), Some(later));
        assert!(v.pull_events().is_empty(), "already available: no event");
    }

    #[test]
    fn restore_emits_nothing() {
        let v = version();
        let mut restored = BackupVersion::restore(VersionParts {
            id: v.id(),
            plan: v.plan_id(),
            server: v.server_id(),
            run: v.run_id(),
            kind: v.kind(),
            created_at: v.created_at(),
            file: v.file().clone(),
            original_size: v.original_size(),
            stored_size: v.stored_size(),
            sha256: v.sha256().clone(),
            contents: v.contents().clone(),
            warnings: 2,
            pinned: true,
            status: VersionStatus::Available,
            last_verified_at: None,
            copies: Vec::new(),
            dedup: None,
            version: 3,
        });
        assert!(restored.pull_events().is_empty());
        assert_eq!(restored.version(), 3);
        assert!(restored.is_pinned());
    }

    fn sha(c: char) -> Sha256 {
        Sha256::new(c.to_string().repeat(64)).unwrap()
    }

    #[test]
    fn a_transferred_copy_is_released_only_once_verified() {
        let mut v = version();
        let (from, to) = (THIS_MAC_DESTINATION, DestinationId::new());
        assert!(!v.is_transferred(from, to));
        assert_eq!(
            v.release_transferred(from, to, now()),
            Err(DomainError::CopyNotTransferred)
        );
        // A different SHA-256 is never recorded as transferred.
        assert_eq!(
            v.copy_transferred(from, to, (ByteSize::new(1), sha('b')), now()),
            Err(DomainError::CopyNotTransferred)
        );
        v.copy_transferred(from, to, (ByteSize::new(212_000_000), sha('a')), now())
            .unwrap();
        assert!(v.is_transferred(from, to));
        // The primary is the source of a pending copy: hand it over first.
        let usb = DestinationId::new();
        v.copy_pending(usb, TargetRole::Copy, now()).unwrap();
        assert_eq!(
            v.release_transferred(from, to, now()),
            Err(DomainError::PrimaryHasPendingCopies)
        );
        assert!(v.hand_over_primary(from, to));
        assert!(v.copy(to).unwrap().is_primary());
        // Pinned versions move too.
        v.pin(now()).unwrap();
        v.release_transferred(from, to, now()).unwrap();
        assert!(matches!(
            v.copy(from).unwrap().state(),
            CopyState::Deleted { reason: DeletionReason::Transferred { to: t }, .. } if *t == to
        ));
        assert!(v.status().is_available());
        assert_eq!(v.readable_in(), vec![to]);
    }

    proptest::proptest! {
        /// Whatever happens in between (failed copies, wrong hashes, copies of another
        /// destination, pending copies), the copy of the source is released only when the
        /// same file is available in the new destination.
        #[test]
        fn nothing_is_released_before_it_is_verified(
            steps in proptest::collection::vec(0u8..6, 0..24)
        ) {
            let mut v = version();
            let (from, to, usb) = (THIS_MAC_DESTINATION, DestinationId::new(), DestinationId::new());
            for step in steps {
                let verified = v.is_transferred(from, to);
                let before = v.copy(from).map(|c| c.state().clone());
                match step {
                    0 => { let _ = v.copy_transferred(from, to, (ByteSize::new(1), sha('a')), now()); }
                    1 => { let _ = v.copy_transferred(from, to, (ByteSize::new(1), sha('c')), now()); }
                    2 => { let _ = v.copy_failed(to, TargetRole::Copy, "x", "x", now()); }
                    3 => { let _ = v.copy_pending(usb, TargetRole::Copy, now()); }
                    4 => { let _ = v.hand_over_primary(from, to); }
                    _ => {
                        let released = v.release_transferred(from, to, now()).is_ok();
                        proptest::prop_assert!(!released || verified);
                    }
                }
                let after = v.copy(from).map(|c| c.state().clone());
                if after.as_ref().is_some_and(CopyState::is_deleted) && !before.as_ref().is_some_and(CopyState::is_deleted) {
                    proptest::prop_assert!(verified);
                }
            }
        }
    }

    #[test]
    fn a_deduplicated_version_takes_its_sizes_from_its_statistics() {
        use crate::catalog::{DedupStats, DedupStatsParts};
        use crate::shared::DedupKeyId;
        let stats = DedupStats::new(DedupStatsParts {
            logical_bytes: ByteSize::new(4_200_000_000),
            new_raw_bytes: ByteSize::new(150_000_000),
            new_stored_bytes: ByteSize::new(120_000_000),
            reused_bytes: ByteSize::new(4_050_000_000),
            files_read: 12,
            files_reused: 18_228,
            chunks_total: 4_100,
            chunks_new: 140,
            key: DedupKeyId::from_bytes([3; 8]),
            parent: Some(VersionId::new()),
        })
        .unwrap();
        let mut v = BackupVersion::record(
            NewVersion {
                id: VersionId::new(),
                plan: PlanId::new(),
                server: ServerId::new(),
                run: RunId::new(),
                kind: SourceKind::Files,
                created_at: now(),
                file: RepositoryPath::new("web-01/files-var-www/2026-11-26_031500.tree.zst")
                    .unwrap(),
                original_size: ByteSize::ZERO,
                stored_size: ByteSize::ZERO,
                sha256: Sha256::new("a".repeat(64)).unwrap(),
                contents: ContentsSummary::Files {
                    files: 18_240,
                    directories: 900,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: Some(stats),
            },
            now(),
        );
        assert_eq!(v.format(), VersionFormat::Dedup);
        assert_eq!(v.original_size(), ByteSize::new(4_200_000_000));
        assert_eq!(v.stored_size(), ByteSize::new(120_000_000));
        assert_eq!(v.dedup(), Some(&stats));
        let events = v.pull_events();
        assert!(matches!(
            &events[0],
            DomainEvent::VersionRecorded { format: VersionFormat::Dedup, dedup: Some(d), stored_size, .. }
                if *d == stats && *stored_size == ByteSize::new(120_000_000)
        ));
        assert_eq!(version().format(), VersionFormat::Zip);
    }
}
