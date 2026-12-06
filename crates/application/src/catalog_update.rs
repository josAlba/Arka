//! Read-modify-write of a [`BackupVersion`] under optimistic concurrency (SDD §6.5).
//!
//! Many components change the same version at once (retention, the synchronizer, the
//! verification, transfers, `PinVersion`…). Each change re-reads the version, decides again
//! on what it reads and saves with the version it read; on a conflict it starts over, so a
//! decision is never applied to a state that has changed meanwhile (e.g. retention never
//! deletes a copy of a version that was pinned while it was deciding).

use arka_domain::catalog::BackupVersion;
use arka_domain::shared::VersionId;

use crate::error::AppError;
use crate::ports::{RepoError, VersionRepository};

/// How many times a change is retried on a concurrent write before giving up.
pub(crate) const MAX_ATTEMPTS: u32 = 5;

/// Re-reads `id`, applies `change` and saves it, retrying on [`RepoError::Conflict`].
///
/// `change` returns `Ok(None)` to give up without saving (the version no longer needs the
/// change), or `Ok(Some(value))` to save. Returns the saved version and the value, or `None`
/// when the version does not exist or `change` gave up.
pub(crate) async fn update_version<T>(
    repo: &dyn VersionRepository,
    id: VersionId,
    mut change: impl FnMut(&mut BackupVersion) -> Result<Option<T>, AppError>,
) -> Result<Option<(BackupVersion, T)>, AppError> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        let Some(mut version) = repo.get(id).await? else {
            return Ok(None);
        };
        let Some(value) = change(&mut version)? else {
            return Ok(None);
        };
        match repo.save(&mut version).await {
            Ok(()) => return Ok(Some((version, value))),
            Err(RepoError::Conflict { .. }) if attempt < MAX_ATTEMPTS => {
                tracing::debug!(version_id = %id, attempt, "version changed meanwhile: retrying");
            }
            Err(e) => return Err(e.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use arka_time::Timestamp;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    use arka_domain::catalog::BackupVersion;
    use arka_domain::shared::{PlanId, VersionId};
    use async_trait::async_trait;
    use futures::executor::block_on;

    use super::update_version;
    use crate::ports::{RepoError, VersionRepository};
    use crate::testing::{MemoryOutbox, MemoryVersionRepository, fake_sha256};

    fn sample_version() -> BackupVersion {
        use arka_domain::catalog::{ContentsSummary, NewVersion, RepositoryPath};
        use arka_domain::shared::{ByteSize, RunId, ServerId};
        use arka_domain::tasks::SourceKind;
        let now = Timestamp::now();
        let mut v = BackupVersion::record(
            NewVersion {
                id: VersionId::new(),
                plan: PlanId::new(),
                server: ServerId::new(),
                run: RunId::new(),
                kind: SourceKind::Files,
                created_at: now,
                file: RepositoryPath::new("web-01/files-www/a.zip").unwrap(),
                original_size: ByteSize::new(10),
                stored_size: ByteSize::new(5),
                sha256: fake_sha256(b"zip"),
                contents: ContentsSummary::Files {
                    files: 1,
                    directories: 0,
                    breakdown: vec![],
                },
                warnings: 0,
                dedup: None,
            },
            now,
        );
        v.pull_events();
        v
    }

    /// Pins the version on the first `save`, before letting it through: the caller's save
    /// then conflicts and must re-read.
    struct PinFirst {
        inner: MemoryVersionRepository,
        saves: AtomicU32,
    }

    #[async_trait]
    impl VersionRepository for PinFirst {
        async fn get(&self, id: VersionId) -> Result<Option<BackupVersion>, RepoError> {
            self.inner.get(id).await
        }
        async fn list_by_plan(&self, plan: PlanId) -> Result<Vec<BackupVersion>, RepoError> {
            self.inner.list_by_plan(plan).await
        }
        async fn list_by_destination(
            &self,
            destination: arka_domain::shared::DestinationId,
        ) -> Result<Vec<BackupVersion>, RepoError> {
            self.inner.list_by_destination(destination).await
        }
        async fn has_dedup_versions(
            &self,
            destination: arka_domain::shared::DestinationId,
        ) -> Result<bool, RepoError> {
            self.inner.has_dedup_versions(destination).await
        }
        async fn save(&self, version: &mut BackupVersion) -> Result<(), RepoError> {
            if self.saves.fetch_add(1, Ordering::SeqCst) == 0 {
                let mut other = self.inner.get(version.id()).await?.unwrap();
                other.pin(Timestamp::now()).unwrap();
                self.inner.save(&mut other).await?;
            }
            self.inner.save(version).await
        }
    }

    #[test]
    fn a_conflict_re_reads_and_decides_again() {
        let repo = PinFirst {
            inner: MemoryVersionRepository::new(Arc::new(MemoryOutbox::default())),
            saves: AtomicU32::new(0),
        };
        let mut v = sample_version();
        block_on(repo.inner.save(&mut v)).unwrap();
        let mut seen_pinned = Vec::new();
        let result = block_on(update_version(&repo, v.id(), |v| {
            seen_pinned.push(v.is_pinned());
            // Gives up once it sees the pin, like retention does.
            Ok(if v.is_pinned() { None } else { Some(()) })
        }))
        .unwrap();
        assert!(result.is_none());
        assert_eq!(seen_pinned, [false, true]);
        assert!(repo.inner.get_sync(v.id()).unwrap().is_pinned());
    }

    #[test]
    fn a_stale_save_is_a_conflict() {
        let repo = MemoryVersionRepository::new(Arc::new(MemoryOutbox::default()));
        let mut v = sample_version();
        block_on(repo.save(&mut v)).unwrap();
        let mut a = repo.get_sync(v.id()).unwrap();
        let mut b = a.clone();
        a.pin(Timestamp::now()).unwrap();
        block_on(repo.save(&mut a)).unwrap();
        b.unpin(Timestamp::now()).unwrap();
        assert!(matches!(
            block_on(repo.save(&mut b)),
            Err(RepoError::Conflict { .. })
        ));
    }
}
