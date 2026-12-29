//! The copy synchronizer (SDD §10.6): delivers the `Pending` copies of a destination once it
//! is back, reading the version from the copy of the **primary** (a remote primary is
//! downloaded to a private staging folder first; another sound copy if the primary cannot be
//! read or is damaged) and checking its SHA-256 before delivering it, then applies the retention that waited for
//! the destination, deletes the files of copies deleted while it was away and the leftovers
//! of interrupted deliveries.
//!
//! It never touches the staging folder of a run, and nothing it does changes the result of
//! the run that created a version. The infrastructure drives it (triggers, back-off,
//! semaphores and the power assertion); this is one pass over one destination.

use std::collections::BTreeSet;
use std::sync::Arc;

use arka_domain::catalog::{BackupVersion, CopyState, RepositoryPath};
use arka_domain::shared::{DestinationId, RunId, VersionId};
use arka_domain::storage::Destination;
use arka_domain::tasks::{BackupPlan, TargetRole};
use futures::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use super::StorageContext;
use super::dedup::{DedupOpenError, ReplicateError, ReplicateRequest, TargetLock};
use super::dto::DeliveryProgressDto;
use super::support::{
    PlanRef, apply_retention, deliver, enforce_quota, load_destination, observe_quota, quota_fit,
    quota_reached_message, retention_paused,
};
use crate::error::AppError;
use crate::ports::{
    Delivery, DestinationStore, StagingArea, StoreError, Transfer, TransferContext,
};

/// Live progress of the deliveries (`destination://progress`).
pub trait DeliveryProgressSink: Send + Sync {
    fn publish(&self, progress: DeliveryProgressDto);
    /// The pass over `destination` ended.
    fn finished(&self, destination: DestinationId);
}

/// Nobody listens.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoProgress;

impl DeliveryProgressSink for NoProgress {
    fn publish(&self, _progress: DeliveryProgressDto) {}
    fn finished(&self, _destination: DestinationId) {}
}

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub delivered: u32,
    pub failed: u32,
    /// Still pending: the destination went away or the primary is not readable now.
    pub still_pending: u32,
    /// Deleted by the retention that waited for the destination.
    pub retention_deleted: u32,
    /// Files of copies deleted while the destination was away.
    pub purged: u32,
    /// Copies freed by the maximum space of the destination (SDD §6.11.3).
    pub quota_freed: u32,
    /// Leftovers of interrupted deliveries.
    pub orphans: u32,
    /// The destination is not reachable: nothing was done (the copies wait).
    pub unavailable: bool,
}

/// See the module docs.
pub struct CopySynchronizer {
    ctx: StorageContext,
    progress: Arc<dyn DeliveryProgressSink>,
}

/// Where the version to deliver comes from.
enum Origin {
    /// A file of this computer (a volume primary): read in place.
    Local(std::path::PathBuf),
    /// Downloaded to `staging/<sync id>/`, removed afterwards.
    Downloaded(RunId, std::path::PathBuf),
}

impl CopySynchronizer {
    #[must_use]
    pub fn new(ctx: StorageContext, progress: Arc<dyn DeliveryProgressSink>) -> Self {
        Self { ctx, progress }
    }

    /// Destinations with copies waiting (pending), for the periodic retries.
    pub async fn pending_destinations(&self) -> Result<Vec<DestinationId>, AppError> {
        Ok(self
            .ctx
            .reader
            .list()
            .await?
            .into_iter()
            .filter(|r| r.pending > 0 && r.destination.is_enabled())
            .map(|r| r.destination.id())
            .collect())
    }

    /// One pass over `destination`. `Err` only for internal errors.
    pub async fn deliver(
        &self,
        destination: DestinationId,
        cancel: &CancellationToken,
    ) -> Result<SyncReport, AppError> {
        let result = self.pass(destination, cancel).await;
        self.progress.finished(destination);
        result
    }

    async fn pass(
        &self,
        destination_id: DestinationId,
        cancel: &CancellationToken,
    ) -> Result<SyncReport, AppError> {
        let mut report = SyncReport::default();
        let destination = load_destination(&*self.ctx.destinations, destination_id).await?;
        if !destination.is_enabled() {
            return Ok(report);
        }
        let store = match self.ctx.stores.store(&destination).await {
            Ok(store) => store,
            Err(e) => {
                tracing::info!(destination = %destination_id, error = %e, "synchronizer: destination not usable");
                report.unavailable = true;
                return Ok(report);
            }
        };
        match store.status().await {
            Ok(s) if s.mounted => {}
            _ => {
                report.unavailable = true;
                return Ok(report);
            }
        }
        let plans: Vec<BackupPlan> = self
            .ctx
            .plans
            .list()
            .await?
            .into_iter()
            .filter(|p| p.targets().contains(destination_id))
            .collect();
        let mut queue: Vec<(BackupPlan, VersionId)> = Vec::new();
        for plan in &plans {
            for v in self.ctx.versions.list_by_plan(plan.id()).await? {
                if v.copy(destination_id)
                    .is_some_and(|c| c.state().is_pending())
                    && !v.status().is_deleted()
                {
                    queue.push((plan.clone(), v.id()));
                }
            }
        }
        let total = u32::try_from(queue.len()).unwrap_or(u32::MAX);
        let mut gone = false;
        for (i, (plan, version_id)) in queue.iter().enumerate() {
            if cancel.is_cancelled() || gone {
                report.still_pending += 1;
                continue;
            }
            let remaining = total.saturating_sub(u32::try_from(i).unwrap_or(u32::MAX));
            match self
                .deliver_one(&destination, &*store, plan, *version_id, remaining, cancel)
                .await?
            {
                Delivered::Yes => report.delivered += 1,
                Delivered::Failed => report.failed += 1,
                Delivered::Later => report.still_pending += 1,
                Delivered::DestinationGone => {
                    report.still_pending += 1;
                    gone = true;
                }
            }
        }
        if report.delivered > 0 {
            self.ctx.observer.delivered(destination_id);
        }
        if gone || cancel.is_cancelled() {
            return Ok(report);
        }
        // A transfer from or to it is running: its retention waits (SDD §6.11.2).
        if retention_paused(&self.ctx, destination_id).await {
            tracing::info!(destination = %destination_id, "synchronizer: retention waits for a transfer");
            return Ok(report);
        }
        for plan in &plans {
            // The retention that waited for the destination.
            match apply_retention(
                &self.ctx,
                &*self.ctx.versions,
                PlanRef::of(plan),
                destination_id,
                &*store,
                None,
            )
            .await
            {
                Ok(outcome) => report.retention_deleted += outcome.deleted,
                Err(e) => {
                    tracing::warn!(plan_id = %plan.id(), error = %e, "synchronizer: retention skipped")
                }
            }
            report.purged += self.purge_deleted(plan, destination_id, &*store).await;
            match store.remove_orphans(plan.repo_subdir()).await {
                Ok(n) => report.orphans += n,
                Err(StoreError::NotFound(_)) => {}
                Err(e) => tracing::debug!(error = %e, "synchronizer: orphans not removed"),
            }
        }
        // The maximum space, once the retention of every plan ran (SDD §6.11.3).
        match enforce_quota(&self.ctx, destination_id, &*store).await {
            Ok(outcome) => report.quota_freed = outcome.deleted,
            Err(e) => {
                tracing::warn!(destination = %destination_id, error = %e, "synchronizer: quota skipped")
            }
        }
        tracing::info!(destination = %destination_id, ?report, "synchronizer pass finished");
        Ok(report)
    }

    /// Delivers the copy of one version.
    async fn deliver_one(
        &self,
        destination: &Destination,
        store: &dyn DestinationStore,
        plan: &BackupPlan,
        version_id: VersionId,
        remaining: u32,
        cancel: &CancellationToken,
    ) -> Result<Delivered, AppError> {
        let Some(version) = self.ctx.versions.get(version_id).await? else {
            return Ok(Delivered::Later);
        };
        // `StopAndWarn`: a copy that does not fit in the maximum space fails (SDD §6.11.3).
        if destination
            .quota()
            .is_some_and(|q| q.when_full() == arka_domain::storage::QuotaPolicy::StopAndWarn)
            && let Some(fit) = quota_fit(&self.ctx, destination, version.stored_size()).await?
            && !fit.fits()
        {
            let now = self.ctx.clock.now();
            let message = quota_reached_message(destination);
            self.update(version_id, |v| {
                v.copy_failed(
                    destination.id(),
                    TargetRole::Copy,
                    QUOTA_REACHED,
                    message.clone(),
                    now,
                )
            })
            .await?;
            observe_quota(&self.ctx, destination.id(), None, true).await;
            return Ok(Delivered::Failed);
        }
        // A deduplicated version: the chunks the destination lacks, then its tree.
        if version.format().is_dedup() {
            return self
                .deliver_dedup(destination, plan, &version, remaining, cancel)
                .await;
        }
        let Some(origin) = self.origin(&version, plan, destination.id()).await? else {
            return Ok(Delivered::Later);
        };
        let file = match &origin {
            Origin::Local(p) | Origin::Downloaded(_, p) => p.clone(),
        };
        // The origin is sound: whatever is there under the name of this copy (a damaged copy
        // being repaired, or a delivery cut before it was recorded) gives way to it.
        if let Err(e) = clear_leftover(store, &version, destination.id()).await {
            if let Origin::Downloaded(run, _) = origin {
                let _ = self.ctx.staging.cleanup(run).await;
            }
            tracing::info!(version_id = %version_id, error = %e, "synchronizer: leftover not removed; the copy keeps waiting");
            return Ok(if matches!(e, StoreError::Unavailable(_)) {
                Delivered::DestinationGone
            } else {
                Delivered::Later
            });
        }
        let started = self.ctx.clock.now();
        let (progress, dest, plan_id) = (
            self.progress.clone(),
            destination.id().to_string(),
            plan.id().to_string(),
        );
        let (version_str, total) = (version_id.to_string(), version.stored_size().bytes());
        let clock = self.ctx.clock.clone();
        let trace = Arc::new(crate::ports::BandwidthTrace::default());
        let limit = trace.clone();
        let ctx = TransferContext::new(cancel.clone(), move |t: Transfer| {
            let secs = (clock.now() - started).as_millis().max(1);
            progress.publish(DeliveryProgressDto {
                destination_id: dest.clone(),
                version_id: version_str.clone(),
                plan_id: plan_id.clone(),
                bytes_done: t.bytes,
                bytes_total: Some(total),
                remaining,
                throughput_bps: u64::try_from(i128::from(t.bytes) * 1000 / secs).unwrap_or(0),
                limit_bps: limit.limit_bps(),
            });
        })
        .with_trace(trace);
        let result = deliver(
            &*self.ctx.encryptor,
            destination,
            store,
            &file,
            version.file(),
            version.sha256(),
            Delivery::Copy,
            &ctx,
        )
        .await;
        if let Origin::Downloaded(run, _) = origin
            && let Err(e) = self.ctx.staging.cleanup(run).await
        {
            tracing::warn!(error = %e, "synchronizer: download not removed");
        }
        let now = self.ctx.clock.now();
        let outcome = match result {
            Ok(stored) => {
                self.update(version_id, |v| {
                    v.copy_stored(destination.id(), TargetRole::Copy, stored.stored(), now)?;
                    if stored.key.is_some() {
                        v.seal_checked_copy(destination.id(), stored.key.clone())?;
                    }
                    Ok(())
                })
                .await?;
                super::support::record_speed(
                    &*self.ctx.outbox,
                    destination.id(),
                    arka_domain::storage::SpeedDirection::Write,
                    arka_domain::storage::SpeedOrigin::Sync,
                    stored.size,
                    stored.elapsed_ms,
                    None,
                    ctx.trace().was_throttled(),
                    now,
                )
                .await;
                Delivered::Yes
            }
            Err(e) if e.is_transient() => {
                tracing::info!(version_id = %version_id, error = %e, "synchronizer: copy still pending");
                if matches!(e, StoreError::Unavailable(_)) {
                    Delivered::DestinationGone
                } else {
                    Delivered::Later
                }
            }
            Err(e) => {
                tracing::warn!(version_id = %version_id, error = %e, "synchronizer: copy failed");
                let message = copy_failure_message(destination, &e);
                self.update(version_id, |v| {
                    v.copy_failed(
                        destination.id(),
                        TargetRole::Copy,
                        e.code(),
                        message.clone(),
                        now,
                    )
                })
                .await?;
                Delivered::Failed
            }
        };
        Ok(outcome)
    }

    /// Delivers the copy of a deduplicated version (ADR-013 §6): from the primary (or,
    /// when it cannot be read now, another destination with the version available), only
    /// the chunks the destination lacks, its segment and the tree. The destination is held
    /// by the runtime of the synchronizer.
    async fn deliver_dedup(
        &self,
        destination: &Destination,
        plan: &BackupPlan,
        version: &BackupVersion,
        remaining: u32,
        cancel: &CancellationToken,
    ) -> Result<Delivered, AppError> {
        let primary_id = plan.targets().primary().destination();
        let mut sources: Vec<DestinationId> = version
            .copies()
            .iter()
            .filter(|c| c.destination() != destination.id() && c.state().is_available())
            .map(arka_domain::catalog::VersionCopy::destination)
            .collect();
        sources.sort_by_key(|id| *id != primary_id);
        let started = self.ctx.clock.now();
        let (progress, dest, plan_id, version_str) = (
            self.progress.clone(),
            destination.id().to_string(),
            plan.id().to_string(),
            version.id().to_string(),
        );
        let clock = self.ctx.clock.clone();
        let trace = Arc::new(crate::ports::BandwidthTrace::default());
        let limit = trace.clone();
        let ctx = TransferContext::new(cancel.clone(), move |t: Transfer| {
            let secs = (clock.now() - started).as_millis().max(1);
            progress.publish(DeliveryProgressDto {
                destination_id: dest.clone(),
                version_id: version_str.clone(),
                plan_id: plan_id.clone(),
                bytes_done: t.bytes,
                bytes_total: None,
                remaining,
                throughput_bps: u64::try_from(i128::from(t.bytes) * 1000 / secs).unwrap_or(0),
                limit_bps: limit.limit_bps(),
            });
        })
        .with_trace(trace);
        for source_id in sources {
            if cancel.is_cancelled() {
                return Ok(Delivered::Later);
            }
            let Ok(Some(source)) = self.ctx.destinations.get(source_id).await else {
                continue;
            };
            if source.is_removed() {
                continue;
            }
            let Ok(store) = self.ctx.stores.store(&source).await else {
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                continue;
            }
            let request = ReplicateRequest {
                plan: plan.id(),
                tree: version.file().clone(),
                sha256: version.sha256().clone(),
                lock: TargetLock::Held,
            };
            let write_started = std::time::Instant::now();
            match self
                .ctx
                .repositories
                .replicate(&source, destination, request, &ctx)
                .await
            {
                Ok(copy) => {
                    let now = self.ctx.clock.now();
                    self.update(version.id(), |v| {
                        v.copy_stored(
                            destination.id(),
                            TargetRole::Copy,
                            (copy.stored_size, copy.stored_sha256.clone()),
                            now,
                        )?;
                        if copy.key.is_some() {
                            v.seal_checked_copy(destination.id(), copy.key.clone())?;
                        }
                        Ok(())
                    })
                    .await?;
                    super::support::record_speed(
                        &*self.ctx.outbox,
                        destination.id(),
                        arka_domain::storage::SpeedDirection::Write,
                        arka_domain::storage::SpeedOrigin::Sync,
                        copy.stored_size,
                        super::support::elapsed_ms(write_started),
                        None,
                        ctx.trace().was_throttled(),
                        now,
                    )
                    .await;
                    return Ok(Delivered::Yes);
                }
                // Another source may have it, or be readable now.
                Err(ReplicateError::Source(e)) => {
                    tracing::info!(version_id = %version.id(), source = %source_id, error = %e, "synchronizer: source not usable for a deduplicated copy");
                }
                Err(e) if e.is_transient() => {
                    tracing::info!(version_id = %version.id(), error = %e, "synchronizer: copy still pending");
                    return Ok(match e {
                        ReplicateError::Target(DedupOpenError::Store(StoreError::Unavailable(
                            _,
                        ))) => Delivered::DestinationGone,
                        _ => Delivered::Later,
                    });
                }
                Err(e) => {
                    tracing::warn!(version_id = %version.id(), error = %e, "synchronizer: copy failed");
                    let error = e.as_store_error();
                    let message = copy_failure_message(destination, &error);
                    let now = self.ctx.clock.now();
                    self.update(version.id(), |v| {
                        v.copy_failed(
                            destination.id(),
                            TargetRole::Copy,
                            error.code(),
                            message.clone(),
                            now,
                        )
                    })
                    .await?;
                    return Ok(Delivered::Failed);
                }
            }
        }
        Ok(Delivered::Later)
    }

    /// The version to deliver to `destination`, read from the copy of the primary or, when
    /// it is not readable now or turns out damaged, from another destination that has it
    /// (SDD §10.6). Every candidate is checked against the SHA-256 of the version before it
    /// is used: a damaged copy is marked `Corrupt` (its event opens the alert) and never
    /// spreads to the other destinations. `None`: no sound copy is readable now.
    async fn origin(
        &self,
        version: &BackupVersion,
        plan: &BackupPlan,
        destination: DestinationId,
    ) -> Result<Option<Origin>, AppError> {
        let primary_id = plan.targets().primary().destination();
        let primary = version
            .copy(primary_id)
            .or_else(|| version.primary_copy())
            .map(arka_domain::catalog::VersionCopy::destination);
        let mut sources: Vec<DestinationId> = primary.into_iter().collect();
        sources.extend(
            version
                .copies()
                .iter()
                .map(arka_domain::catalog::VersionCopy::destination)
                .filter(|id| *id != destination && Some(*id) != primary),
        );
        for source in sources {
            match self.read_copy(version, source).await {
                Read::Sound(origin) => return Ok(Some(origin)),
                Read::Unreadable => {}
                Read::Damaged => {
                    tracing::warn!(version_id = %version.id(), %source, "synchronizer: the copy does not match the SHA-256 of the version: marked corrupt");
                    let now = self.ctx.clock.now();
                    self.update(version.id(), |v| v.mark_copy_corrupt(source, now))
                        .await?;
                }
            }
        }
        Ok(None)
    }

    /// The copy of `source`, read in place or downloaded (decrypted if sealed), and checked
    /// against the SHA-256 of the version.
    async fn read_copy(&self, version: &BackupVersion, source: DestinationId) -> Read {
        let Some(copy) = version.copy(source) else {
            return Read::Unreadable;
        };
        if !matches!(copy.state(), CopyState::Available) {
            return Read::Unreadable;
        }
        let Ok(Some(destination)) = self.ctx.destinations.get(source).await else {
            return Read::Unreadable;
        };
        if destination.is_removed() {
            return Read::Unreadable;
        }
        let Ok(store) = self.ctx.stores.store(&destination).await else {
            return Read::Unreadable;
        };
        if copy.is_sealed() {
            return self.decrypted_origin(version, &destination, &*store).await;
        }
        let origin = if let Some(local) = store.local_file(version.file()) {
            Origin::Local(local)
        } else {
            let run = RunId::new();
            let Some(path) = download(
                &*self.ctx.staging,
                &*store,
                version.file(),
                run,
                version.file().file_name(),
            )
            .await
            else {
                return Read::Unreadable;
            };
            Origin::Downloaded(run, path)
        };
        let path = match &origin {
            Origin::Local(p) | Origin::Downloaded(_, p) => p.clone(),
        };
        let read = match self.ctx.staging.sha256(&path).await {
            Ok(sha) if sha == *version.sha256() => return Read::Sound(origin),
            Ok(_) => Read::Damaged,
            Err(e) => {
                tracing::info!(version_id = %version.id(), %source, error = %e, "synchronizer: copy not read");
                Read::Unreadable
            }
        };
        if let Origin::Downloaded(run, _) = origin {
            let _ = self.ctx.staging.cleanup(run).await;
        }
        read
    }

    /// The copy of an encrypted primary, decrypted into the staging area (SDD §16.1): only
    /// when its identity is unlocked (or its password remembered); otherwise the copy keeps
    /// waiting. The clear file must have the SHA-256 of the version.
    async fn decrypted_origin(
        &self,
        version: &BackupVersion,
        primary: &arka_domain::storage::Destination,
        store: &dyn DestinationStore,
    ) -> Read {
        let identity = match self.ctx.keys.identity(primary, store).await {
            Ok(Some(identity)) => identity,
            Ok(None) => {
                tracing::info!(version_id = %version.id(), destination = %primary.id(), "synchronizer: the copy is encrypted and locked; the copy keeps waiting");
                return Read::Unreadable;
            }
            Err(e) => {
                tracing::warn!(version_id = %version.id(), error = %e, "synchronizer: keys not read");
                return Read::Unreadable;
            }
        };
        let run = RunId::new();
        let sealed_file = version.file().sealed();
        let sealed = match store.local_file(&sealed_file) {
            Some(local) => local,
            None => {
                let Some(path) = download(
                    &*self.ctx.staging,
                    store,
                    &sealed_file,
                    run,
                    sealed_file.file_name(),
                )
                .await
                else {
                    return Read::Unreadable;
                };
                path
            }
        };
        let Ok(clear) = self.ctx.staging.path(run, version.file().file_name()).await else {
            let _ = self.ctx.staging.cleanup(run).await;
            return Read::Unreadable;
        };
        let decrypted = self
            .ctx
            .keys
            .encryptor()
            .decrypt_file(&identity, &sealed, &clear)
            .await;
        match decrypted {
            Ok(sha) if sha == *version.sha256() => Read::Sound(Origin::Downloaded(run, clear)),
            Ok(_) => {
                tracing::warn!(version_id = %version.id(), "synchronizer: the decrypted copy does not match its SHA-256");
                let _ = self.ctx.staging.cleanup(run).await;
                Read::Damaged
            }
            Err(e) => {
                tracing::warn!(version_id = %version.id(), error = %e, "synchronizer: copy not decrypted");
                let _ = self.ctx.staging.cleanup(run).await;
                Read::Unreadable
            }
        }
    }

    /// Re-reads, mutates and saves a version, retrying on a concurrent change (SDD §6.5):
    /// a copy delivered here is never undone by a retention or a verification saving an
    /// older read of the version.
    async fn update(
        &self,
        id: VersionId,
        mut change: impl FnMut(&mut BackupVersion) -> Result<(), arka_domain::DomainError>,
    ) -> Result<(), AppError> {
        crate::catalog_update::update_version(&*self.ctx.versions, id, |version| {
            if version.status().is_deleted() {
                return Ok(None);
            }
            change(version)?;
            Ok(Some(()))
        })
        .await?;
        Ok(())
    }

    /// Deletes the files of the copies marked deleted while the destination was away.
    async fn purge_deleted(
        &self,
        plan: &BackupPlan,
        destination: DestinationId,
        store: &dyn DestinationStore,
    ) -> u32 {
        let Ok(versions) = self.ctx.versions.list_by_plan(plan.id()).await else {
            return 0;
        };
        let mut seen = BTreeSet::new();
        let mut purged = 0;
        for v in versions {
            let deleted = v.copy(destination).is_some_and(|c| c.state().is_deleted());
            let file = v.copy_file(destination);
            if !deleted || !seen.insert(file.clone()) {
                continue;
            }
            if !matches!(store.exists(&file).await, Ok(true)) {
                continue;
            }
            if let Ok(tree) =
                super::support::delete_copy_file(&self.ctx, destination, store, &v, &file).await
            {
                purged += 1;
                if tree {
                    self.ctx
                        .compaction
                        .compact(destination, super::ports::CompactionReason::AfterRetention);
                }
            }
        }
        purged
    }
}

/// Copies a file of `store` to `staging/<run>/<name>` (the caller cleans it up).
pub(crate) async fn download(
    staging: &dyn StagingArea,
    store: &dyn DestinationStore,
    file: &RepositoryPath,
    run: RunId,
    name: &str,
) -> Option<std::path::PathBuf> {
    let mut reader = store.open(file).await.ok()?;
    let mut writer = staging.writer(run, name).await.ok()?;
    let copied = futures::io::copy(&mut reader, &mut writer).await;
    let closed = writer.close().await;
    if copied.is_err() || closed.is_err() {
        let _ = staging.cleanup(run).await;
        return None;
    }
    staging.path(run, name).await.ok()
}

/// Deletes the file a pending copy may have in `destination` (in clear or encrypted): no
/// pending copy is recorded as stored, so it is a damaged copy to replace (SDD §10.8) or the
/// rest of a delivery cut before it was recorded, and the stores never overwrite a version.
async fn clear_leftover(
    store: &dyn DestinationStore,
    version: &BackupVersion,
    destination: DestinationId,
) -> Result<(), StoreError> {
    if !version
        .copy(destination)
        .is_some_and(|c| c.state().is_pending())
    {
        return Ok(());
    }
    for file in [version.file().clone(), version.file().sealed()] {
        if store.exists(&file).await? {
            tracing::info!(version_id = %version.id(), %destination, %file, "synchronizer: replacing the file of a pending copy");
            match store.delete(&file).await {
                Ok(()) | Err(StoreError::NotFound(_)) => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

/// The code of a copy refused by the maximum space of its destination (SDD §6.11.3).
pub const QUOTA_REACHED: &str = "quota_reached";

/// A copy read as the origin of a delivery.
enum Read {
    /// It has the SHA-256 of the version.
    Sound(Origin),
    /// Not readable now (away, locked, not available): it keeps waiting.
    Unreadable,
    /// Read, but its content is not the version.
    Damaged,
}

enum Delivered {
    Yes,
    Failed,
    Later,
    DestinationGone,
}

/// The actionable Spanish message of a copy that cannot be delivered.
#[must_use]
pub fn copy_failure_message(destination: &Destination, error: &StoreError) -> String {
    match error {
        StoreError::TooLarge(m) => format!(
            "{} usa FAT32 (máx. 4 GB por fichero) → formatéalo en exFAT o APFS ({m})",
            destination.name()
        ),
        StoreError::DiskFull(m) => {
            format!(
                "Sin espacio en {} → Revisar retención ({m})",
                destination.name()
            )
        }
        StoreError::Denied(m) => format!(
            "{} rechazó el acceso → Revisar las credenciales del destino ({m})",
            destination.name()
        ),
        other => format!("No se pudo guardar en {}: {other}", destination.name()),
    }
}
