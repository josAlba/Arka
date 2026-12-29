//! The transfer of the copies of a destination to another one (SDD §6.11.2), in the safe
//! order: **copy** every available copy of the scope to the same relative path of the new
//! destination and **check its SHA-256** there (repeating skips what is already verified, so
//! a resumed transfer continues where it stopped) → **retarget** the plans → a **final
//! pass** (versions stored in the source meanwhile) → **clean** (only `Move`): release from
//! the source each copy verified in the new destination → remove the source if asked and
//! nobody uses it.
//!
//! Nothing is deleted from the source before it is verified in the new destination; a
//! failure of one version skips it (and keeps it in the source); a transient failure pauses
//! the transfer (`Failed { resumable }`); a cancellation leaves what was copied recorded and
//! the source untouched. The infrastructure drives it (one transfer per destination with
//! the semaphore of the synchronizer, the power assertion); this runs one transfer.

use arka_time::{SignedDuration, Timestamp};
use std::path::PathBuf;
use std::sync::Arc;

use arka_domain::catalog::{BackupVersion, RepositoryPath};
use arka_domain::shared::{ByteSize, DestinationId, RunId, TransferId, VersionId};
use arka_domain::storage::{Destination, DestinationTransfer, TransferMode};
use arka_domain::tasks::{BackupPlan, check_targets};
use futures::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

use super::StorageContext;
use super::crypto::UnlockedIdentity;
use super::dedup::{DedupOpenError, ReplicateError, ReplicateRequest, TargetLock};
use super::dto::{DeliveryProgressDto, DestinationTransferDto, TransferProgressDto};
use super::support::load_destination;
use super::sync::DeliveryProgressSink;
use crate::error::AppError;
use crate::ports::{Delivery, DestinationStore, StoreError, Transfer, TransferContext};

/// Live progress of the transfers (`transfer://progress`) and of their two lines
/// (`destination://progress` for the source and the new destination).
pub trait TransferProgressSink: Send + Sync {
    fn publish(&self, progress: TransferProgressDto);
    /// The transfer stopped (finished, failed or cancelled).
    fn finished(&self, transfer: TransferId);
}

/// Nobody listens.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoTransferProgress;

impl TransferProgressSink for NoTransferProgress {
    fn publish(&self, _progress: TransferProgressDto) {}
    fn finished(&self, _transfer: TransferId) {}
}

/// See the module docs.
pub struct DestinationTransferService {
    ctx: StorageContext,
    progress: Arc<dyn TransferProgressSink>,
    lines: Arc<dyn DeliveryProgressSink>,
}

/// How a pass or a step ended.
enum Step {
    Done,
    /// Cancelled: the transfer was recorded as cancelled.
    Cancelled,
    /// A destination failed: the transfer was recorded as failed.
    Failed,
}

/// What reading a version from the source gave.
enum Origin {
    Local(PathBuf),
    Downloaded(RunId, PathBuf),
}

impl Origin {
    fn path(&self) -> &std::path::Path {
        match self {
            Self::Local(p) | Self::Downloaded(_, p) => p,
        }
    }
}

/// Both sides of a running transfer.
struct Sides {
    from: Destination,
    to: Destination,
    from_store: Arc<dyn DestinationStore>,
    to_store: Arc<dyn DestinationStore>,
    /// The identity of the source, when it is unlocked (its encrypted copies are decrypted
    /// and encrypted again for the new destination, SDD §6.11.2).
    from_identity: Option<UnlockedIdentity>,
}

impl DestinationTransferService {
    #[must_use]
    pub fn new(
        ctx: StorageContext,
        progress: Arc<dyn TransferProgressSink>,
        lines: Arc<dyn DeliveryProgressSink>,
    ) -> Self {
        Self {
            ctx,
            progress,
            lines,
        }
    }

    /// Runs the transfer `id` (queued). `cancel` stops it ("Cancelar", or Arka closing:
    /// then `shutdown` is cancelled too and the transfer is left paused and resumable instead
    /// of cancelled). `Err` only for internal errors.
    pub async fn run(
        &self,
        id: TransferId,
        cancel: &CancellationToken,
        shutdown: &CancellationToken,
    ) -> Result<DestinationTransferDto, AppError> {
        let mut trees_released = false;
        let result = self.drive(id, cancel, shutdown, &mut trees_released).await;
        self.progress.finished(id);
        if let Ok(t) = &result {
            self.lines.finished(t.from());
            self.lines.finished(t.to());
            // Moving released trees of deduplicated versions: their packs are freed by a
            // compaction of the source (ADR-013 §6).
            if trees_released {
                self.ctx
                    .compaction
                    .compact(t.from(), super::ports::CompactionReason::Manual);
            }
            // The retention (and the quota) that waited, and the copies pending for them.
            self.ctx.sync.deliver_now(Some(t.from()));
            self.ctx.sync.deliver_now(Some(t.to()));
        }
        result.map(|t| DestinationTransferDto::of(&t))
    }

    async fn drive(
        &self,
        id: TransferId,
        cancel: &CancellationToken,
        shutdown: &CancellationToken,
        trees_released: &mut bool,
    ) -> Result<DestinationTransfer, AppError> {
        let stop = Stop { cancel, shutdown };
        // The versions already handled by a pass of this run (the final pass only takes the
        // new ones; a resumed transfer starts again and skips what is verified).
        let mut seen = std::collections::HashSet::new();
        let mut t = self
            .ctx
            .transfers
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("transfer", id))?;
        if *t.state() != arka_domain::storage::TransferState::Queued {
            return Ok(t);
        }
        t.begin()?;
        self.save(&mut t).await?;
        if cancel.is_cancelled() {
            self.cancelled(&mut t, &stop).await?;
            return Ok(t);
        }
        tracing::info!(transfer_id = %id, from = %t.from(), to = %t.to(), mode = t.mode().as_str(), "transfer started");
        let sides = match self.sides(&t).await {
            Ok(sides) => sides,
            Err((culprit, reason)) => {
                self.fail(&mut t, culprit, true, reason).await?;
                return Ok(t);
            }
        };
        // 1. Copy.
        match self.pass(&mut t, &sides, &stop, &mut seen).await? {
            Step::Done => {}
            Step::Cancelled | Step::Failed => return Ok(t),
        }
        if cancel.is_cancelled() {
            self.cancelled(&mut t, &stop).await?;
            return Ok(t);
        }
        // 2. Retarget the plans.
        t.begin_retargeting()?;
        self.save(&mut t).await?;
        if t.retarget_plans() {
            self.retarget(&t).await?;
        }
        // 3. Final pass: what a run stored in the source meanwhile.
        match self.pass(&mut t, &sides, &stop, &mut seen).await? {
            Step::Done => {}
            Step::Cancelled | Step::Failed => return Ok(t),
        }
        if t.retarget_plans() {
            self.hand_over(&t).await?;
        }
        // 4. Clean (only Move).
        if t.mode() == TransferMode::Move {
            t.begin_cleaning()?;
            self.save(&mut t).await?;
            match self.clean(&mut t, &sides, &stop, trees_released).await? {
                Step::Done => {}
                Step::Cancelled | Step::Failed => return Ok(t),
            }
            // 5. Remove the source if asked and nobody uses it.
            if t.remove_source() {
                self.remove_source(&t).await?;
            }
        }
        t.succeed(self.ctx.clock.now())?;
        self.save(&mut t).await?;
        tracing::info!(transfer_id = %id, progress = ?t.progress(), "transfer finished");
        Ok(t)
    }

    async fn save(&self, t: &mut DestinationTransfer) -> Result<(), AppError> {
        self.ctx.transfers.save(t).await.map_err(Into::into)
    }

    async fn fail(
        &self,
        t: &mut DestinationTransfer,
        culprit: DestinationId,
        resumable: bool,
        reason: String,
    ) -> Result<(), AppError> {
        tracing::warn!(transfer_id = %t.id(), %culprit, resumable, %reason, "transfer failed");
        t.fail(culprit, resumable, reason, self.ctx.clock.now())?;
        self.save(t).await
    }

    async fn cancelled(
        &self,
        t: &mut DestinationTransfer,
        stop: &Stop<'_>,
    ) -> Result<Step, AppError> {
        if stop.shutdown.is_cancelled() {
            // Arka is closing: paused, "Reanudar" continues it.
            self.fail(
                t,
                t.to(),
                true,
                "Arka se cerró durante la transferencia".into(),
            )
            .await?;
            return Ok(Step::Failed);
        }
        tracing::info!(transfer_id = %t.id(), "transfer cancelled");
        t.cancel(self.ctx.clock.now())?;
        self.save(t).await?;
        Ok(Step::Cancelled)
    }

    /// Both destinations, connected.
    async fn sides(&self, t: &DestinationTransfer) -> Result<Sides, (DestinationId, String)> {
        let side = |id: DestinationId| async move {
            let destination = load_destination(&*self.ctx.destinations, id)
                .await
                .map_err(|e| (id, e.to_string()))?;
            let store = self
                .ctx
                .stores
                .store(&destination)
                .await
                .map_err(|e| (id, format!("{}: {e}", destination.name())))?;
            if !store.status().await.is_ok_and(|s| s.mounted) {
                return Err((id, format!("{} no está conectado", destination.name())));
            }
            Ok((destination, store))
        };
        let (from, from_store) = side(t.from()).await?;
        let (to, to_store) = side(t.to()).await?;
        let from_identity = self
            .ctx
            .keys
            .identity(&from, &*from_store)
            .await
            .unwrap_or_else(|e| {
                tracing::debug!(destination = %from.id(), error = %e, "transfer: keys not read");
                None
            });
        Ok(Sides {
            from,
            to,
            from_store,
            to_store,
            from_identity,
        })
    }

    /// The plans of the scope (deleted plans excluded).
    async fn plans(&self, t: &DestinationTransfer) -> Result<Vec<BackupPlan>, AppError> {
        Ok(self
            .ctx
            .plans
            .list()
            .await?
            .into_iter()
            .filter(|p| t.scope().includes(p.id()))
            .collect())
    }

    /// The versions of the scope with an available copy in the source, oldest first.
    async fn candidates(&self, t: &DestinationTransfer) -> Result<Vec<BackupVersion>, AppError> {
        let mut out = Vec::new();
        for plan in self.plans(t).await? {
            out.extend(
                self.ctx
                    .versions
                    .list_by_plan(plan.id())
                    .await?
                    .into_iter()
                    .filter(|v| {
                        !v.status().is_deleted()
                            && v.copy(t.from()).is_some_and(|c| c.state().is_available())
                    }),
            );
        }
        out.sort_by_key(|v| (v.created_at(), v.id()));
        Ok(out)
    }

    /// One copy pass over the scope.
    async fn pass(
        &self,
        t: &mut DestinationTransfer,
        sides: &Sides,
        stop: &Stop<'_>,
        seen: &mut std::collections::HashSet<VersionId>,
    ) -> Result<Step, AppError> {
        let cancel = stop.cancel;
        let candidates: Vec<BackupVersion> = self
            .candidates(t)
            .await?
            .into_iter()
            .filter(|v| seen.insert(v.id()))
            .collect();
        let bytes: ByteSize = candidates.iter().map(|v| copy_size(v, t.from())).sum();
        t.plan_pass(u32::try_from(candidates.len()).unwrap_or(u32::MAX), bytes)?;
        self.save(t).await?;
        let max_file = sides
            .to_store
            .file_system()
            .and_then(arka_domain::storage::FileSystemKind::max_file_size);
        let started = self.ctx.clock.now();
        for version in candidates {
            if cancel.is_cancelled() {
                return self.cancelled(t, stop).await;
            }
            let size = copy_size(&version, t.from());
            if version.is_transferred(t.from(), t.to()) {
                t.record_present(size)?;
                continue;
            }
            // A deduplicated version travels as packs of at most 64 MiB: no file limit.
            if !version.format().is_dedup() && max_file.is_some_and(|max| size.bytes() > max) {
                tracing::info!(version_id = %version.id(), "transfer: version too large for the new destination");
                t.record_too_large(size)?;
                self.save(t).await?;
                continue;
            }
            self.publish(t, &version, 0, started);
            match self.copy_one(t, sides, &version, started, cancel).await {
                Ok(Copied::Yes {
                    stored,
                    key,
                    resealed,
                    elapsed_ms,
                    throttled,
                }) => {
                    let (from, to, now) = (t.from(), t.to(), self.ctx.clock.now());
                    let recorded = self
                        .update(version.id(), |v| {
                            if resealed {
                                v.copy_resealed(
                                    from,
                                    to,
                                    stored.clone(),
                                    version.sha256(),
                                    key.clone(),
                                    now,
                                )
                            } else {
                                v.copy_transferred(from, to, stored.clone(), now)
                            }
                        })
                        .await;
                    super::support::record_speed(
                        &*self.ctx.outbox,
                        to,
                        arka_domain::storage::SpeedDirection::Write,
                        arka_domain::storage::SpeedOrigin::Transfer,
                        stored.0,
                        elapsed_ms,
                        None,
                        throttled,
                        now,
                    )
                    .await;
                    match recorded {
                        Ok(()) => t.record_copied(size)?,
                        Err(e) => {
                            tracing::warn!(version_id = %version.id(), error = %e, "transfer: copy not recorded");
                            t.record_failed(size)?;
                        }
                    }
                }
                Ok(Copied::Skipped(why)) => {
                    tracing::warn!(version_id = %version.id(), %why, "transfer: version skipped");
                    t.record_failed(size)?;
                }
                Ok(Copied::TooLarge) => t.record_too_large(size)?,
                Ok(Copied::Cancelled) => return self.cancelled(t, stop).await,
                Err((culprit, reason)) => {
                    self.fail(t, culprit, true, reason).await?;
                    return Ok(Step::Failed);
                }
            }
            self.save(t).await?;
            self.publish(t, &version, size.bytes(), started);
        }
        Ok(Step::Done)
    }

    /// Copies one version and checks it in the new destination.
    async fn copy_one(
        &self,
        t: &DestinationTransfer,
        sides: &Sides,
        version: &BackupVersion,
        started: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<Copied, (DestinationId, String)> {
        if version.format().is_dedup() {
            return self
                .copy_one_dedup(t, sides, version, started, cancel)
                .await;
        }
        let path = version.copy_file(t.from());
        let source_key = version.copy(t.from()).and_then(|c| c.key().cloned());
        let target_key = sides.to.encryption().map(|e| e.key.clone());
        let expected = version
            .copy(t.from())
            .and_then(|c| c.sha256().cloned())
            .unwrap_or_else(|| version.sha256().clone());
        // Same key (or both in clear): the file travels as it is. Otherwise it is decrypted
        // (if it was encrypted) and encrypted again for the new destination (SDD §6.11.2).
        let as_is = source_key == target_key;
        let target = match &target_key {
            Some(_) => version.file().sealed(),
            None => version.file().clone(),
        };
        if !as_is && source_key.is_some() && sides.from_identity.is_none() {
            return Err((
                t.from(),
                format!(
                    "Desbloquea «{}» para pasar sus copias cifradas",
                    sides.from.name()
                ),
            ));
        }
        let origin = match self.read(&*sides.from_store, &path).await {
            Ok(origin) => origin,
            Err(e) if is_destination_gone(&e) => return Err(store_failure(&sides.from, &e)),
            Err(e) => return Ok(Copied::Skipped(format!("ilegible en el origen: {e}"))),
        };
        // The source is hashed before anything is written (or replaced) in the new destination:
        // a rotten file or a cut download must not travel, let alone release the source.
        match self.ctx.staging.sha256(origin.path()).await {
            Ok(actual) if actual == expected => {}
            Ok(_) => {
                self.cleanup(&origin).await;
                return Ok(Copied::Skipped(format!(
                    "el fichero de {} no coincide con su huella",
                    sides.from.name()
                )));
            }
            Err(e) => {
                self.cleanup(&origin).await;
                // Unplugged while it was being read: the transfer pauses, it skips nothing.
                let gone = match sides.from_store.status().await {
                    Ok(status) => !status.mounted,
                    Err(status) => is_destination_gone(&status),
                };
                if gone {
                    return Err(store_failure(
                        &sides.from,
                        &StoreError::Unavailable(sides.from.name().to_string()),
                    ));
                }
                return Ok(Copied::Skipped(format!("ilegible en el origen: {e}")));
            }
        }
        let prepared = if as_is {
            Ok((origin.path().to_path_buf(), expected.clone(), None))
        } else {
            self.reseal(version, sides, &origin, source_key.is_some())
                .await
        };
        let (file, sha, scratch) = match prepared {
            Ok(prepared) => prepared,
            Err(why) => {
                self.cleanup(&origin).await;
                return Ok(Copied::Skipped(why));
            }
        };
        // Only now, with a checked file to put in its place, what is at the same path goes: the
        // leftover of an interrupted transfer, or a copy nothing proves is this version.
        if let Err(e) = self.make_room(sides, version, &target).await {
            self.cleanup(&origin).await;
            if let Some(run) = scratch {
                let _ = self.ctx.staging.cleanup(run).await;
            }
            return Err(e);
        }
        let ctx = self.transfer_context(t, version, started, cancel);
        let write_started = std::time::Instant::now();
        let stored = sides
            .to_store
            .store(&file, &target, &sha, Delivery::Copy, &ctx)
            .await;
        let elapsed_ms = super::support::elapsed_ms(write_started);
        self.cleanup(&origin).await;
        if let Some(run) = scratch
            && let Err(e) = self.ctx.staging.cleanup(run).await
        {
            tracing::warn!(error = %e, "transfer: re-encrypted file not removed");
        }
        let stored = match stored {
            Ok(stored) => stored,
            Err(_) if cancel.is_cancelled() => return Ok(Copied::Cancelled),
            Err(StoreError::TooLarge(_)) => return Ok(Copied::TooLarge),
            Err(e) if e.is_transient() || is_destination_gone(&e) => {
                return Err(store_failure(&sides.to, &e));
            }
            Err(e @ (StoreError::Denied(_) | StoreError::DiskFull(_))) => {
                return Err(store_failure(&sides.to, &e));
            }
            Err(e) => return Ok(Copied::Skipped(e.to_string())),
        };
        // Check it in the new destination before it counts.
        match sides.to_store.checksum(&target).await {
            Ok(Some(actual)) if actual != sha => {
                let _ = sides.to_store.delete(&target).await;
                return Ok(Copied::Skipped(format!(
                    "la huella en {} no coincide",
                    sides.to.name()
                )));
            }
            Ok(_) => {}
            Err(e) if is_destination_gone(&e) || e.is_transient() => {
                return Err(store_failure(&sides.to, &e));
            }
            Err(e) => return Ok(Copied::Skipped(e.to_string())),
        }
        Ok(Copied::Yes {
            stored: (stored.size, sha),
            key: target_key,
            resealed: !as_is,
            elapsed_ms,
            throttled: ctx.trace().was_throttled(),
        })
    }

    /// Deletes the file at `target` in the new destination, if any. A copy the registry
    /// counted on is recorded as missing first: if the write that follows is cut, the
    /// registry does not name a file that is gone.
    async fn make_room(
        &self,
        sides: &Sides,
        version: &BackupVersion,
        target: &RepositoryPath,
    ) -> Result<(), (DestinationId, String)> {
        match sides.to_store.exists(target).await {
            Ok(true) => {}
            Ok(false) | Err(StoreError::NotFound(_)) => return Ok(()),
            Err(e) if e.is_transient() => return Err(store_failure(&sides.to, &e)),
            Err(_) => return Ok(()),
        }
        let to = sides.to.id();
        if version.copy(to).is_some_and(|c| c.state().is_available()) {
            let now = self.ctx.clock.now();
            self.update(version.id(), |v| v.mark_copy_missing(to, now))
                .await
                .map_err(|e| (to, e.to_string()))?;
        }
        match sides.to_store.delete(target).await {
            Ok(()) | Err(StoreError::NotFound(_)) => Ok(()),
            Err(e) => Err(store_failure(&sides.to, &e)),
        }
    }

    /// Copies one deduplicated version (ADR-013 §6): only the chunks the new destination
    /// lacks, read from the source (decrypted when it encrypts: it must be unlocked) and
    /// encrypted for the new destination when it encrypts, then the tree, read back and
    /// checked there. Both destinations are held by the runtime of the transfer.
    async fn copy_one_dedup(
        &self,
        t: &DestinationTransfer,
        sides: &Sides,
        version: &BackupVersion,
        started: Timestamp,
        cancel: &CancellationToken,
    ) -> Result<Copied, (DestinationId, String)> {
        let source_key = version.copy(t.from()).and_then(|c| c.key().cloned());
        let locked = |d: &Destination| {
            (
                d.id(),
                format!("Desbloquea «{}» para pasar sus copias cifradas", d.name()),
            )
        };
        if source_key.is_some() && sides.from_identity.is_none() {
            return Err(locked(&sides.from));
        }
        let ctx = self.transfer_context(t, version, started, cancel);
        let request = ReplicateRequest {
            plan: version.plan_id(),
            tree: version.file().clone(),
            sha256: version.sha256().clone(),
            lock: TargetLock::Held,
        };
        let write_started = std::time::Instant::now();
        let result = self
            .ctx
            .repositories
            .replicate(&sides.from, &sides.to, request, &ctx)
            .await;
        let copy = match result {
            Ok(copy) => copy,
            Err(_) if cancel.is_cancelled() => return Ok(Copied::Cancelled),
            Err(ReplicateError::Cancelled) => return Ok(Copied::Cancelled),
            Err(ReplicateError::Source(StoreError::Locked(_))) => {
                return Err(locked(&sides.from));
            }
            Err(ReplicateError::Source(StoreError::NotFound(m))) => {
                return Ok(Copied::Skipped(format!("ilegible en el origen: {m}")));
            }
            Err(ReplicateError::Source(e)) => {
                if e.is_transient() || is_destination_gone(&e) {
                    return Err(store_failure(&sides.from, &e));
                }
                return Ok(Copied::Skipped(format!("ilegible en el origen: {e}")));
            }
            Err(ReplicateError::Target(DedupOpenError::Store(e))) => {
                if e.is_transient()
                    || is_destination_gone(&e)
                    || matches!(e, StoreError::Denied(_) | StoreError::DiskFull(_))
                {
                    return Err(store_failure(&sides.to, &e));
                }
                return Ok(Copied::Skipped(e.to_string()));
            }
            Err(ReplicateError::Target(DedupOpenError::KeyLocked)) => {
                return Err((
                    t.to(),
                    format!(
                        "Desbloquea «{}» una vez para guardar copias incrementales",
                        sides.to.name()
                    ),
                ));
            }
            Err(ReplicateError::Target(DedupOpenError::InUse(host))) => {
                return Err((
                    t.to(),
                    format!(
                        "Otro equipo ({host}) está usando {} para sus copias incrementales",
                        sides.to.name()
                    ),
                ));
            }
            Err(e @ (ReplicateError::Busy | ReplicateError::Target(_))) => {
                return Ok(Copied::Skipped(e.to_string()));
            }
        };
        Ok(Copied::Yes {
            resealed: source_key != copy.key,
            stored: (copy.stored_size, copy.stored_sha256),
            key: copy.key,
            elapsed_ms: super::support::elapsed_ms(write_started),
            throttled: ctx.trace().was_throttled(),
        })
    }

    /// Prepares the file for a new destination with another key: decrypts the copy of the
    /// source (when it is encrypted), checks the clear file against the SHA-256 of the
    /// version and encrypts it for the new destination (when it encrypts). Returns the file
    /// to store, its SHA-256 and the scratch folder to remove afterwards.
    async fn reseal(
        &self,
        version: &BackupVersion,
        sides: &Sides,
        origin: &Origin,
        sealed: bool,
    ) -> Result<(PathBuf, arka_domain::shared::Sha256, Option<RunId>), String> {
        let run = RunId::new();
        let result = self.reseal_into(run, version, sides, origin, sealed).await;
        if result.is_err() {
            let _ = self.ctx.staging.cleanup(run).await;
        }
        result.map(|(file, sha)| (file, sha, Some(run)))
    }

    async fn reseal_into(
        &self,
        run: RunId,
        version: &BackupVersion,
        sides: &Sides,
        origin: &Origin,
        sealed: bool,
    ) -> Result<(PathBuf, arka_domain::shared::Sha256), String> {
        let encryptor = self.ctx.keys.encryptor().clone();
        let clear = if sealed {
            let identity = sides
                .from_identity
                .as_ref()
                .ok_or_else(|| "origen bloqueado".to_owned())?;
            let clear = self
                .ctx
                .staging
                .path(run, version.file().file_name())
                .await
                .map_err(|e| e.to_string())?;
            let sha = encryptor
                .decrypt_file(identity, origin.path(), &clear)
                .await
                .map_err(|e| format!("no se pudo descifrar: {e}"))?;
            if sha != *version.sha256() {
                return Err("el contenido descifrado no coincide con su huella".into());
            }
            clear
        } else {
            origin.path().to_path_buf()
        };
        match sides.to.encryption() {
            None => Ok((clear, version.sha256().clone())),
            Some(encryption) => {
                let out = self
                    .ctx
                    .staging
                    .path(run, version.file().sealed().file_name())
                    .await
                    .map_err(|e| e.to_string())?;
                let sha = encryptor
                    .encrypt_file(&encryption.recipient, &clear, &out)
                    .await
                    .map_err(|e| format!("no se pudo cifrar: {e}"))?;
                Ok((out, sha))
            }
        }
    }

    /// The source copy of `path`: in place on a volume, else downloaded to the staging area.
    async fn read(
        &self,
        store: &dyn DestinationStore,
        path: &RepositoryPath,
    ) -> Result<Origin, StoreError> {
        if let Some(local) = store.local_file(path) {
            return Ok(Origin::Local(local));
        }
        let mut reader = store.open(path).await?;
        let run = RunId::new();
        let result = async {
            let mut writer = self.ctx.staging.writer(run, path.file_name()).await?;
            futures::io::copy(&mut reader, &mut writer)
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?;
            writer
                .close()
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?;
            self.ctx.staging.path(run, path.file_name()).await
        }
        .await;
        match result {
            Ok(p) => Ok(Origin::Downloaded(run, p)),
            Err(e) => {
                let _ = self.ctx.staging.cleanup(run).await;
                Err(e)
            }
        }
    }

    async fn cleanup(&self, origin: &Origin) {
        if let Origin::Downloaded(run, _) = origin
            && let Err(e) = self.ctx.staging.cleanup(*run).await
        {
            tracing::warn!(error = %e, "transfer: download not removed");
        }
    }

    fn transfer_context(
        &self,
        t: &DestinationTransfer,
        version: &BackupVersion,
        started: Timestamp,
        cancel: &CancellationToken,
    ) -> TransferContext {
        let (progress, lines, clock) = (
            self.progress.clone(),
            self.lines.clone(),
            self.ctx.clock.clone(),
        );
        let base = TransferProgressDto {
            transfer_id: t.id().to_string(),
            from_id: t.from().to_string(),
            to_id: t.to().to_string(),
            state: t.state().into(),
            versions_done: done_of(t),
            versions_total: t.progress().versions_total,
            bytes_done: t.progress().bytes_done.bytes(),
            bytes_total: t.progress().bytes_total.bytes(),
            throughput_bps: 0,
            eta_s: None,
            current: Some(version.file().file_name().to_owned()),
            limit_bps: None,
        };
        let (version_id, plan_id, total) = (
            version.id().to_string(),
            version.plan_id().to_string(),
            copy_size(version, t.from()).bytes(),
        );
        let trace = Arc::new(crate::ports::BandwidthTrace::default());
        let limit = trace.clone();
        TransferContext::new(cancel.clone(), move |tr: Transfer| {
            let mut dto = base.clone();
            dto.bytes_done = dto.bytes_done.saturating_add(tr.bytes);
            let throughput = throughput(dto.bytes_done, clock.now() - started);
            dto.throughput_bps = throughput;
            dto.limit_bps = limit.limit_bps();
            dto.eta_s = crate::ports::eta_seconds(
                dto.bytes_total.saturating_sub(dto.bytes_done),
                throughput,
                dto.limit_bps,
            );
            publish_lines(&*lines, &dto, &version_id, &plan_id, tr.bytes, total);
            progress.publish(dto);
        })
        .with_trace(trace)
    }

    fn publish(
        &self,
        t: &DestinationTransfer,
        version: &BackupVersion,
        bytes_in_version: u64,
        started: Timestamp,
    ) {
        let p = t.progress();
        let throughput = throughput(p.bytes_done.bytes(), self.ctx.clock.now() - started);
        let dto = TransferProgressDto {
            transfer_id: t.id().to_string(),
            from_id: t.from().to_string(),
            to_id: t.to().to_string(),
            state: t.state().into(),
            versions_done: done_of(t),
            versions_total: p.versions_total,
            bytes_done: p.bytes_done.bytes(),
            bytes_total: p.bytes_total.bytes(),
            throughput_bps: throughput,
            eta_s: eta(
                p.bytes_total.bytes().saturating_sub(p.bytes_done.bytes()),
                throughput,
            ),
            current: Some(version.file().file_name().to_owned()),
            limit_bps: None,
        };
        publish_lines(
            &*self.lines,
            &dto,
            &version.id().to_string(),
            &version.plan_id().to_string(),
            bytes_in_version,
            copy_size(version, t.from()).bytes(),
        );
        self.progress.publish(dto);
    }

    /// Re-reads, mutates and saves a version, retrying on a concurrent change (SDD §6.5).
    async fn update(
        &self,
        id: VersionId,
        mut change: impl FnMut(&mut BackupVersion) -> Result<(), arka_domain::DomainError>,
    ) -> Result<(), AppError> {
        crate::catalog_update::update_version(&*self.ctx.versions, id, |version| {
            change(version)?;
            Ok(Some(()))
        })
        .await?;
        Ok(())
    }

    /// The plans of the scope stop using the source: the new destination takes its place
    /// (same role and retention), in one save per plan.
    async fn retarget(&self, t: &DestinationTransfer) -> Result<(), AppError> {
        let destinations = self.ctx.destinations.list().await?;
        for mut plan in self.plans(t).await? {
            let Some(targets) = plan.targets().retarget(t.from(), t.to()) else {
                continue;
            };
            if let Err(e) = check_targets(&targets, plan.source(), &destinations) {
                tracing::warn!(plan_id = %plan.id(), error = %e, "transfer: plan not retargeted");
                continue;
            }
            plan.change_targets(targets, self.ctx.clock.now())?;
            self.ctx.plans.save(&mut plan).await?;
        }
        Ok(())
    }

    /// Where the new destination became the primary of a plan, its copies become the
    /// primary ones (the source of the pending copies).
    async fn hand_over(&self, t: &DestinationTransfer) -> Result<(), AppError> {
        for plan in self.plans(t).await? {
            if plan.targets().primary().destination() != t.to() {
                continue;
            }
            for v in self.ctx.versions.list_by_plan(plan.id()).await? {
                if v.copy(t.from()).is_some_and(|c| c.is_primary())
                    && v.is_transferred(t.from(), t.to())
                {
                    let (from, to) = (t.from(), t.to());
                    self.update(v.id(), |v| {
                        v.hand_over_primary(from, to);
                        Ok(())
                    })
                    .await?;
                }
            }
        }
        Ok(())
    }

    /// `Move`: releases from the source every copy verified in the new destination.
    async fn clean(
        &self,
        t: &mut DestinationTransfer,
        sides: &Sides,
        stop: &Stop<'_>,
        trees_released: &mut bool,
    ) -> Result<Step, AppError> {
        let (from, to) = (t.from(), t.to());
        for version in self.candidates(t).await? {
            if stop.cancel.is_cancelled() {
                return self.cancelled(t, stop).await;
            }
            if !version.is_transferred(from, to) {
                continue; // Too large, unreadable or failed: it stays in the source.
            }
            // The registry first (re-read on a concurrent change, SDD §6.5), then the file:
            // a file that cannot be deleted stays for the synchronizer, which purges the
            // files of deleted copies (SDD §10.6).
            let now = self.ctx.clock.now();
            let released = crate::catalog_update::update_version(
                &*self.ctx.versions,
                version.id(),
                |fresh| {
                    let file = fresh.copy_file(from);
                    match fresh.release_transferred(from, to, now) {
                        Ok(()) => Ok(Some(file)),
                        Err(e) => {
                            tracing::info!(version_id = %fresh.id(), error = %e, "transfer: copy kept in the source");
                            Ok(None)
                        }
                    }
                },
            )
            .await;
            let (fresh, file) = match released {
                Ok(Some(released)) => released,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!(version_id = %version.id(), error = %e, "transfer: release not recorded");
                    continue;
                }
            };
            t.record_released()?;
            self.save(t).await?;
            // The copy of a deduplicated version is its tree: deleted through its
            // repository (its chunks wait for the compaction of the source).
            match super::support::delete_copy_file(
                &self.ctx,
                from,
                &*sides.from_store,
                &fresh,
                &file,
            )
            .await
            {
                Ok(tree) => *trees_released |= tree,
                Err(StoreError::NotFound(_)) => {}
                Err(e) if is_destination_gone(&e) || e.is_transient() => {
                    self.ctx.sync.deliver_now(Some(from));
                    self.fail(t, from, true, store_failure(&sides.from, &e).1)
                        .await?;
                    return Ok(Step::Failed);
                }
                Err(e) => {
                    tracing::warn!(version_id = %version.id(), error = %e, "transfer: source file not deleted, the synchronizer purges it");
                    self.ctx.sync.deliver_now(Some(from));
                }
            }
        }
        Ok(Step::Done)
    }

    async fn remove_source(&self, t: &DestinationTransfer) -> Result<(), AppError> {
        let used = self
            .ctx
            .plans
            .list()
            .await?
            .iter()
            .filter(|p| p.targets().contains(t.from()))
            .count();
        if used > 0 {
            tracing::info!(transfer_id = %t.id(), plans = used, "transfer: source kept (still used)");
            return Ok(());
        }
        let mut source = load_destination(&*self.ctx.destinations, t.from()).await?;
        if source.is_default() {
            return Ok(());
        }
        source.remove(0, self.ctx.clock.now())?;
        self.ctx.destinations.save(&mut source).await?;
        self.ctx.stores.forget(t.from());
        Ok(())
    }
}

/// Why a transfer may stop: the user cancels it, or Arka closes (`shutdown` too).
struct Stop<'a> {
    cancel: &'a CancellationToken,
    shutdown: &'a CancellationToken,
}

enum Copied {
    Yes {
        stored: (ByteSize, arka_domain::shared::Sha256),
        key: Option<arka_domain::storage::KeyId>,
        resealed: bool,
        elapsed_ms: u64,
        /// A bandwidth limit slowed it down (its speed is not a sample, SDD §10.17).
        throttled: bool,
    },
    /// A problem of this version: skipped, kept in the source.
    Skipped(String),
    TooLarge,
    Cancelled,
}

/// The size of the copy of `version` in `destination`.
fn copy_size(version: &BackupVersion, destination: DestinationId) -> ByteSize {
    version
        .copy(destination)
        .and_then(arka_domain::catalog::VersionCopy::stored_size)
        .unwrap_or_else(|| version.stored_size())
}

fn done_of(t: &DestinationTransfer) -> u32 {
    let p = t.progress();
    p.copied + p.already_present + p.too_large + p.failed
}

fn throughput(bytes: u64, elapsed: SignedDuration) -> u64 {
    let ms = u64::try_from(elapsed.as_millis().max(1)).unwrap_or(1);
    bytes.saturating_mul(1000) / ms
}

fn eta(left: u64, throughput: u64) -> Option<u64> {
    (throughput > 0).then(|| left / throughput)
}

/// The two lines of the schematic: particles source → Mac and Mac → new destination.
fn publish_lines(
    lines: &dyn DeliveryProgressSink,
    dto: &TransferProgressDto,
    version_id: &str,
    plan_id: &str,
    bytes: u64,
    total: u64,
) {
    let remaining = dto.versions_total.saturating_sub(dto.versions_done);
    for destination in [&dto.from_id, &dto.to_id] {
        lines.publish(DeliveryProgressDto {
            destination_id: destination.clone(),
            version_id: version_id.to_owned(),
            plan_id: plan_id.to_owned(),
            bytes_done: bytes,
            bytes_total: Some(total),
            remaining,
            throughput_bps: dto.throughput_bps,
            limit_bps: dto.limit_bps,
        });
    }
}

fn is_destination_gone(e: &StoreError) -> bool {
    matches!(e, StoreError::Unavailable(_))
}

fn store_failure(destination: &Destination, e: &StoreError) -> (DestinationId, String) {
    (
        destination.id(),
        super::sync::copy_failure_message(destination, e),
    )
}
