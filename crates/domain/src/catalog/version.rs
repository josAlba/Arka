//! `BackupVersion` aggregate (SDD §6.5).

use chrono::{DateTime, Utc};

use super::{ContentsSummary, DeletionReason, RepositoryPath, VersionStatus};
use crate::shared::{
    ByteSize, DomainError, DomainEvent, PlanId, RunId, ServerId, Sha256, VersionId,
};
use crate::tasks::SourceKind;

/// One entry of the registry of copies: a verified `.zip` in the local repository.
///
/// Invariants: a pinned version cannot be deleted (by retention or by hand) without
/// unpinning it first; `Deleted` is final (the entry stays as history, only the file goes).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupVersion {
    id: VersionId,
    plan: PlanId,
    server: ServerId,
    run: RunId,
    kind: SourceKind,
    created_at: DateTime<Utc>,
    file: RepositoryPath,
    original_size: ByteSize,
    stored_size: ByteSize,
    sha256: Sha256,
    contents: ContentsSummary,
    warnings: u32,
    pinned: bool,
    status: VersionStatus,
    last_verified_at: Option<DateTime<Utc>>,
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
    pub created_at: DateTime<Utc>,
    pub file: RepositoryPath,
    pub original_size: ByteSize,
    pub stored_size: ByteSize,
    pub sha256: Sha256,
    pub contents: ContentsSummary,
    /// Files that changed or vanished during the copy (version "with warnings").
    pub warnings: u32,
}

/// Raw state of a [`BackupVersion`], used only by repositories to rehydrate it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VersionParts {
    pub id: VersionId,
    pub plan: PlanId,
    pub server: ServerId,
    pub run: RunId,
    pub kind: SourceKind,
    pub created_at: DateTime<Utc>,
    pub file: RepositoryPath,
    pub original_size: ByteSize,
    pub stored_size: ByteSize,
    pub sha256: Sha256,
    pub contents: ContentsSummary,
    pub warnings: u32,
    pub pinned: bool,
    pub status: VersionStatus,
    pub last_verified_at: Option<DateTime<Utc>>,
}

impl BackupVersion {
    /// Records a verified version as `Available` (verified at `created_at`). Emits
    /// `VersionRecorded`.
    #[must_use]
    pub fn record(new: NewVersion, now: DateTime<Utc>) -> Self {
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
        } = new;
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
            events: Vec::new(),
        };
        version.events.push(DomainEvent::VersionRecorded {
            version_id: id,
            plan_id: plan,
            server_id: server,
            run_id: run,
            file: version.file.clone(),
            stored_size,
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
            events: Vec::new(),
        }
    }

    /// Protects the version from retention and manual deletion. Emits `VersionPinned`.
    pub fn pin(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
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
    pub fn unpin(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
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
    pub fn delete(
        &mut self,
        reason: DeletionReason,
        now: DateTime<Utc>,
    ) -> Result<(), DomainError> {
        self.ensure_not_deleted()?;
        if self.pinned {
            return Err(DomainError::VersionPinned);
        }
        self.status = VersionStatus::Deleted { reason, at: now };
        self.events.push(DomainEvent::VersionDeleted {
            version_id: self.id,
            plan_id: self.plan,
            reason,
            occurred_at: now,
        });
        Ok(())
    }

    /// A verification (CRC + SHA-256) passed: back to `Available`. Emits `VersionVerified`
    /// only when the status changes (a corrupt or missing version is fine again): the weekly
    /// re-hash of hundreds of intact versions must not flood the activity log.
    pub fn mark_verified(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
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
    pub fn mark_corrupt(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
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
    pub fn mark_missing(&mut self, now: DateTime<Utc>) -> Result<(), DomainError> {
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
    pub const fn created_at(&self) -> DateTime<Utc> {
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
    pub const fn warnings(&self) -> u32 {
        self.warnings
    }

    #[must_use]
    pub const fn is_pinned(&self) -> bool {
        self.pinned
    }

    #[must_use]
    pub const fn status(&self) -> VersionStatus {
        self.status
    }

    #[must_use]
    pub const fn last_verified_at(&self) -> Option<DateTime<Utc>> {
        self.last_verified_at
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use pretty_assertions::assert_eq;

    use super::*;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 11, 26, 3, 15, 0).unwrap()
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
            },
            now(),
        );
        assert_eq!(v.pull_events()[0].name(), "VersionRecorded");
        v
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
            vec!["VersionPinned", "VersionUnpinned", "VersionDeleted"]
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
    fn verifying_an_intact_version_is_quiet() {
        let mut v = version();
        let later = now() + chrono::TimeDelta::days(7);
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
        });
        assert!(restored.pull_events().is_empty());
        assert!(restored.is_pinned());
    }
}
