//! A files plan in **incremental deduplicated** mode (ADR-013 §9, SDD §10.15): the same
//! phases as a zip, with another content.
//!
//! ```text
//! Preparing   the listing of the zip path + the repository of the primary (locks, cache,
//!             previous tree), the change detection of every file and the space check
//! Extracting  read the files that changed (chunked and hashed), reuse the others
//! Compressing (at the same time) new chunks into packs, verified and uploaded as they close
//! Verifying   every chunk the tree names is in the index or in a pack of this run
//! Storing     segment → presence check → `.sha256` → tree (the commit point)
//! Cataloging  BackupVersion { format: Dedup, dedup: stats }; the copies stay pending
//! ```
//!
//! `Cleanup` (always) stops the uploads, deletes the packs uploaded without a segment,
//! releases the locks and removes the staging folder.

use std::collections::HashSet;
use std::sync::atomic::Ordering;

use arka_domain::catalog::{BackupVersion, ContentsSummary, CopyState, NewVersion, RepositoryPath};
use arka_domain::execution::{RunError, RunPhase};
use arka_domain::inventory::AccessKind;
use arka_domain::services::{
    ChangeDetector, DetectionContext, LocalIdentity, ObservedFile, TimePrecision, VersionNamer,
};
use arka_domain::shared::{ByteSize, DestinationId, VersionId};
use arka_domain::storage::{Destination, SpeedDirection, SpeedOrigin};
use arka_domain::tasks::{Source, TargetRole};
use arka_time::{SignedDuration, Timestamp};

use super::{BackupPipeline, Exec, StorageDeps, Work, check, clamp, with_item};
use crate::dto::EntryKind;
use crate::error::AppError;
use crate::execution::breakdown::BreakdownAccumulator;
use crate::execution::failure::{Failure, code, insufficient_space};
use crate::execution::index_builder::{file_row, phases, plan_row};
use crate::execution::listing_spill::{LISTING_BATCH, LISTING_STAGING_NAME, ListingSpillReader};
use crate::ports::{
    ArchiveError, ConnectorErrorKind, INDEX_FORMAT_VERSION, IndexBackup, IndexFileKind,
    IndexFileStatus, IndexIgnoreFile, IndexMeta, IndexServer, ProgressUpdate, RemoteEntry,
    ResolvedAccess, StoreError,
};
use crate::storage::dedup::{
    CommittedVersion, DedupOpenError, DedupWriteRequest, ReplicateRequest, ReplicatedCopy,
    TargetLock,
};
use crate::storage::support::{observe_quota, quota_fit, quota_reached_message, record_speed};
use crate::storage::sync::copy_failure_message;

/// The index format of a version tree (ADR-013, format §7): the version index plus chunks.
const TREE_FORMAT_VERSION: u32 = INDEX_FORMAT_VERSION + 1;

/// How long a run waits for a copy destination that another writer holds (the
/// synchronizer, a compaction); busy longer, the copy stays pending.
const COPY_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// The delivery of a deduplicated version to one copy destination.
enum DedupCopy {
    Stored(DestinationId, ReplicatedCopy),
    Pending(DestinationId),
    Failed(DestinationId, String, String),
}

fn permanent(c: &str, message: impl Into<String>) -> Failure {
    Failure::Run(RunError::permanent(code(c), message))
}

/// An error of the repository: a network or disk hiccup is retried; the rest is permanent.
pub(super) fn store_failure(e: StoreError) -> Failure {
    match e {
        StoreError::Io(m) if m == "cancelled" => Failure::Cancelled,
        StoreError::Io(m) | StoreError::Unavailable(m) => Failure::Run(RunError::transient(
            code("DedupStorage"),
            format!("Error al guardar la copia incremental: {m}"),
        )),
        other => other.into(),
    }
}

fn open_failure(e: DedupOpenError, destination: &str) -> Failure {
    match e {
        DedupOpenError::InUse(host) => permanent(
            "RepositoryInUse",
            format!("Otro equipo ({host}) está usando {destination} para sus copias incrementales"),
        ),
        DedupOpenError::Format(m) => permanent(
            "RepositoryFormat",
            format!(
                "El repositorio incremental de {destination} es de una versión de Arka más \
                 nueva: {m}"
            ),
        ),
        DedupOpenError::EncryptionChanged(encrypted) => permanent(
            "DedupEncryptionChanged",
            if encrypted {
                format!(
                    "El repositorio incremental de {destination} está cifrado y el destino ya \
                     no cifra → Vuelve a activar el cifrado del destino o usa otro destino"
                )
            } else {
                format!(
                    "El repositorio incremental de {destination} se creó sin cifrar y el \
                     destino ahora cifra → Usa otro destino (o desactiva su cifrado) para las \
                     copias incrementales"
                )
            },
        ),
        DedupOpenError::KeyLocked => permanent(
            "DedupKeyMissing",
            format!("Desbloquea {destination} una vez para continuar las copias incrementales"),
        ),
        DedupOpenError::Key(m) => permanent(
            "DedupKeyMissing",
            format!(
                "No se puede leer la clave de las copias incrementales del {}: {m}",
                crate::format::SECRET_STORE
            ),
        ),
        DedupOpenError::Cancelled => Failure::Cancelled,
        DedupOpenError::Store(e) => store_failure(e),
    }
}

/// How precise the dates of the source are (change detection). The listings give whole
/// seconds; FTP may give minutes or days, so every file is read.
const fn precision(kind: AccessKind) -> TimePrecision {
    match kind {
        AccessKind::Ftp => TimePrecision::Coarse,
        // A local file re-written in the same second with the same size is a change only
        // nanosecond timestamps (and the inode/ctime) can see.
        AccessKind::Local => TimePrecision::Nanoseconds,
        _ => TimePrecision::Seconds,
    }
}

fn local_identity(entry: &RemoteEntry) -> Option<LocalIdentity> {
    match (entry.stat.inode, entry.stat.device, entry.stat.changed) {
        (Some(inode), Some(device), Some(ctime)) => Some(LocalIdentity {
            inode,
            device,
            ctime,
        }),
        _ => None,
    }
}

/// The tree name of a new version: the zip name of the same moment with the tree suffix
/// (unique among the zips and trees of the plan).
fn tree_name(created_at: Timestamp, existing: &[String]) -> String {
    let as_zip: Vec<String> = existing
        .iter()
        .map(|n| match tree_stem(n) {
            Some(stem) => format!("{stem}.{}", VersionNamer::EXTENSION),
            None => n.clone(),
        })
        .collect();
    let zip = VersionNamer::name(created_at, &as_zip);
    let stem = zip
        .strip_suffix(&format!(".{}", VersionNamer::EXTENSION))
        .unwrap_or(&zip);
    format!("{stem}.tree.zst")
}

/// The stem of a tree file name (`x.tree.zst` → `x`).
fn tree_stem(name: &str) -> Option<&str> {
    name.strip_suffix(".tree.zst.age")
        .or_else(|| name.strip_suffix(".tree.zst"))
}

impl BackupPipeline {
    /// The rest of an attempt of a deduplicated plan, from the end of the listing.
    #[allow(clippy::too_many_lines)]
    pub(super) async fn attempt_dedup(
        &self,
        exec: &mut Exec,
        conn: &ResolvedAccess,
        work: Work,
        listed_at: Timestamp,
    ) -> Result<BackupVersion, Failure> {
        let snapshot = exec.run.plan().clone();
        let run_id = exec.run.id();
        let Work::Files {
            source,
            listing,
            files,
            directories,
            total: _,
            skipped,
            ignore,
        } = work
        else {
            return Err(Failure::Internal(AppError::Internal(
                "a deduplicated plan with a database source".into(),
            )));
        };
        let Source::Files {
            preserve_metadata, ..
        } = snapshot.source()
        else {
            return Err(Failure::Internal(AppError::Internal(
                "file work for a database source".into(),
            )));
        };
        let (Some(storage), Some(dedup)) = (&self.storage, &self.dedup) else {
            return Err(permanent(
                "DedupUnavailable",
                "Las copias incrementales no están disponibles en esta instalación",
            ));
        };

        // --- Preparing: the repository of the primary -----------------------------------
        let free = self.prepare_primary(exec, storage, ByteSize::ZERO).await?;
        let Some((primary, primary_store)) = exec.primary.clone() else {
            return Err(Failure::Internal(AppError::Internal(
                "no prepared primary".into(),
            )));
        };
        let name = primary.name().as_str().to_owned();
        let versions = self.d.versions.list_by_plan(snapshot.plan_id()).await?;
        let dedup_versions: Vec<&BackupVersion> = versions
            .iter()
            .filter(|v| {
                v.format().is_dedup()
                    && !matches!(
                        v.status(),
                        arka_domain::catalog::VersionStatus::Deleted { .. }
                    )
            })
            .collect();
        let previous = dedup_versions
            .iter()
            .filter(|v| {
                v.copy(primary.id())
                    .is_some_and(|c| matches!(c.state(), CopyState::Available))
            })
            .max_by_key(|v| v.created_at())
            .copied();
        // The periodic full read (SDD §10.15): counted from the last version read whole.
        let last_full = dedup_versions
            .iter()
            .filter(|v| v.dedup().is_some_and(|d| d.parent().is_none()))
            .map(|v| v.created_at())
            .max();
        let full_read = match (snapshot.options().full_read_every(), last_full) {
            (Some(every), Some(last)) => {
                self.now() - last >= SignedDuration::from_hours(24 * (i64::from(every.days())))
            }
            _ => false,
        };
        let staging = self.d.staging.path(run_id, "dedup").await?;
        let request = DedupWriteRequest {
            run: run_id,
            plan: snapshot.plan_id(),
            previous: previous
                .filter(|_| !full_read)
                .map(|v| (v.id(), v.file().clone())),
            staging,
            cancel: exec.cancel.clone(),
        };
        let mut writer = dedup
            .begin_write(&primary, request)
            .await
            .map_err(|e| open_failure(e, &name))?;
        exec.scratch.dedup = Some(writer.cleanup());
        if full_read {
            tracing::info!("Lectura completa periódica: se leen todos los ficheros");
        }

        // The change detection of every file, and what will probably be new.
        let context = DetectionContext {
            key: writer.key(),
            precision: precision(conn.kind()),
            listing_started_at: listed_at,
            full_read,
        };
        tracing::debug!(path = %listing.path.display(), "reading the spilled listing");
        let mut reasons: std::collections::BTreeMap<String, u64> =
            std::collections::BTreeMap::new();
        let mut to_read = 0u64;
        let mut to_read_files = 0u64;
        let mut reader =
            ListingSpillReader::new(self.d.staging.reader(run_id, LISTING_STAGING_NAME).await?);
        while let Some(batch) = reader.next_batch(LISTING_BATCH).await? {
            check(exec)?;
            for file in batch.iter().filter(|e| e.kind == EntryKind::File) {
                let observed = ObservedFile {
                    size: ByteSize::new(file.size),
                    mtime: file.modified,
                    local: local_identity(file),
                };
                let decision = ChangeDetector::decide(
                    &context,
                    &observed,
                    writer.previous(&file.relative).as_ref(),
                );
                if let arka_domain::services::ChangeDecision::Read(reason) = decision {
                    to_read = to_read.saturating_add(file.size);
                    to_read_files += 1;
                    *reasons.entry(format!("{reason:?}")).or_default() += 1;
                }
            }
        }
        let needed = ByteSize::new(to_read);
        let free = free.min(self.d.staging.free_space().await?);
        if needed > free {
            return Err(insufficient_space(needed.saturating_sub(free)));
        }
        tracing::info!(
            files,
            to_read = to_read_files,
            bytes = to_read,
            reasons = ?reasons,
            "Detección de cambios: {to_read_files} de {files} ficheros por leer",
        );
        exec.journal.log(
            self.now(),
            "info",
            format!(
                "Copia incremental: {to_read_files} de {files} ficheros cambiados o nuevos ({})",
                crate::format::bytes(needed)
            ),
        );
        // read + upload.
        exec.meter.total = Some(to_read.saturating_mul(2));
        self.before_hook(exec).await?;
        check(exec)?;
        let files_total = files;
        self.complete(exec, RunPhase::Preparing, needed, files_total)
            .await?;
        check(exec)?;

        // --- Target -----------------------------------------------------------------------
        let created_at = self.now();
        let existing: Vec<String> = versions
            .iter()
            .map(|v| v.file().file_name().to_owned())
            .collect();
        let target =
            RepositoryPath::in_subdir(snapshot.repo_subdir(), &tree_name(created_at, &existing))?;
        let version_id = VersionId::new();

        // --- Extracting + Compressing (packs uploaded as they close) -----------------------
        self.begin(exec, RunPhase::Extracting).await?;
        self.begin(exec, RunPhase::Compressing).await?;
        let (mut read_bytes, mut read_files, mut reused_files) = (0u64, 0u64, 0u64);
        let mut warnings = skipped;
        let mut stored_files = 0u64;
        let mut breakdown = BreakdownAccumulator::default();
        let mut reader =
            ListingSpillReader::new(self.d.staging.reader(run_id, LISTING_STAGING_NAME).await?);
        while let Some(batch) = reader.next_batch(LISTING_BATCH).await? {
            for file in batch {
                check(exec)?;
                if file.kind != EntryKind::File {
                    let mut row = file_row(&file, IndexFileStatus::Stored);
                    if row.kind == IndexFileKind::Symlink {
                        row.status = IndexFileStatus::Skipped;
                        row.note = Some("Enlace simbólico: no se copia".into());
                    }
                    writer.add_entry(row).await.map_err(store_failure)?;
                    continue;
                }
                let mut row = file_row(&file, IndexFileStatus::Stored);
                if !*preserve_metadata {
                    row.mode = None;
                }
                let local = local_identity(&file);
                let observed = ObservedFile {
                    size: ByteSize::new(file.size),
                    mtime: file.modified,
                    local,
                };
                let decision = ChangeDetector::decide(
                    &context,
                    &observed,
                    writer.previous(&file.relative).as_ref(),
                );
                if decision.is_reuse() {
                    writer.reuse(row, local).await.map_err(store_failure)?;
                    reused_files += 1;
                    stored_files += 1;
                    breakdown.add(&file.relative, file.size);
                    continue;
                }
                let reader = match source.open(conn, &file.path).await {
                    Ok(reader) => reader,
                    Err(e) if e.is_not_found() => {
                        self.vanished(exec, &file, "Desapareció antes de copiarse");
                        row.status = IndexFileStatus::Vanished;
                        writer.add_entry(row).await.map_err(store_failure)?;
                        warnings += 1;
                        continue;
                    }
                    Err(e) if e.kind == ConnectorErrorKind::PermissionDenied => {
                        self.unreadable(exec, &file, &e.message);
                        row.status = IndexFileStatus::Unreadable;
                        writer.add_entry(row).await.map_err(store_failure)?;
                        warnings += 1;
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                let ctx =
                    self.transfer(exec, RunPhase::Extracting, read_bytes, Some(to_read_files));
                let ctx = with_item(ctx, read_files, &file.relative);
                let added_row = row.clone();
                match writer.add_file(row, local, reader, &ctx).await {
                    Ok(added) => {
                        read_bytes = read_bytes.saturating_add(added.size);
                        read_files += 1;
                        stored_files += 1;
                        breakdown.add(&file.relative, added.size);
                        if added.size != file.size {
                            tracing::warn!(path = %file.path, listed = file.size, copied = added.size, "file changed during the copy");
                            exec.journal.warn(
                                self.now(),
                                "FileChanged",
                                Some(&file.relative),
                                format!(
                                    "Cambió mientras se copiaba ({} → {} bytes)",
                                    file.size, added.size
                                ),
                            );
                        }
                    }
                    Err(ArchiveError::Source(e)) if e.is_not_found() => {
                        self.vanished(exec, &file, "Desapareció mientras se copiaba");
                        let mut row = added_row;
                        row.status = IndexFileStatus::Vanished;
                        writer.add_entry(row).await.map_err(store_failure)?;
                        warnings += 1;
                    }
                    Err(ArchiveError::Source(e))
                        if e.kind == ConnectorErrorKind::PermissionDenied =>
                    {
                        self.unreadable(exec, &file, &e.message);
                        let mut row = added_row;
                        row.status = IndexFileStatus::Unreadable;
                        writer.add_entry(row).await.map_err(store_failure)?;
                        warnings += 1;
                    }
                    Err(e) => return Err(e.into()),
                }
                let stats = writer.stats();
                exec.sink.publish(ProgressUpdate {
                    phase: RunPhase::Extracting,
                    bytes_done: clamp(
                        read_bytes.saturating_add(stats.uploaded_bytes),
                        exec.meter.total,
                    ),
                    bytes_total: exec.meter.total,
                    items_done: read_files + reused_files,
                    items_total: Some(files_total),
                    current_item: Some(file.relative.clone()),
                    ..ProgressUpdate::phase_start(RunPhase::Extracting)
                });
            }
        }
        check(exec)?;
        let ctx = self.transfer(exec, RunPhase::Compressing, read_bytes, None);
        writer.finish_packs(&ctx).await.map_err(store_failure)?;
        check(exec)?;
        let stats = writer.stats();
        exec.meter.base = read_bytes.saturating_add(stats.uploaded_bytes);
        exec.meter.total = Some(exec.meter.base);
        self.complete(
            exec,
            RunPhase::Extracting,
            ByteSize::new(read_bytes),
            read_files,
        )
        .await?;
        self.complete(
            exec,
            RunPhase::Compressing,
            ByteSize::new(stats.uploaded_bytes),
            stats.packs,
        )
        .await?;
        tracing::info!(
            read = read_files,
            reused = reused_files,
            packs = stats.packs,
            uploaded = stats.uploaded_bytes,
            "Ficheros leídos: {read_files}; reutilizados sin leer: {reused_files}"
        );
        // The copy of a Docker volume is done: its containers can go on (RF-58).
        self.resume_paused(exec).await;
        check(exec)?;

        // --- Verifying: the tree before the commit -----------------------------------------
        self.begin(exec, RunPhase::Verifying).await?;
        let checked = writer.verify().await.map_err(|e| {
            permanent(
                "VerificationFailed",
                format!("La verificación del árbol de la versión falló: {e}"),
            )
        })?;
        let stats = writer.stats();
        self.complete(
            exec,
            RunPhase::Verifying,
            ByteSize::new(stats.logical_bytes),
            checked.chunks,
        )
        .await?;
        check(exec)?;

        // --- Storing: segment, presence and tree ------------------------------------------
        self.begin(exec, RunPhase::Storing).await?;
        check(exec)?; // Last cancellation point: the commit always finishes.
        exec.committing.store(true, Ordering::SeqCst);
        let meta = self.tree_meta(exec, version_id, created_at, &stats, &ignore);
        let ctx = self.transfer(exec, RunPhase::Storing, 0, Some(1));
        let committed = writer
            .commit(meta, &target, &ctx)
            .await
            .map_err(store_failure)?;
        exec.scratch
            .committed
            .push((primary_store.clone(), committed.file.clone()));
        storage.ctx.observer.delivered(primary.id());
        // The copies: each destination of the plan that is connected receives the chunks it
        // lacks, its segment and the tree (ADR-013 §6). A copy never fails the run.
        let copies = self
            .deliver_dedup_copies(exec, storage, &primary, &target, &committed)
            .await?;
        let delivered = 1 + copies
            .iter()
            .filter(|c| matches!(c, DedupCopy::Stored(..)))
            .count();
        self.complete(
            exec,
            RunPhase::Storing,
            committed.stats.new_stored_bytes(),
            u64::try_from(delivered).unwrap_or(u64::MAX),
        )
        .await?;

        // --- Cataloging --------------------------------------------------------------------
        self.begin(exec, RunPhase::Cataloging).await?;
        let now = self.now();
        let new_version = NewVersion {
            id: version_id,
            plan: snapshot.plan_id(),
            server: snapshot.server_id(),
            run: run_id,
            kind: snapshot.source().kind(),
            created_at,
            file: target.clone(),
            original_size: committed.stats.logical_bytes(),
            stored_size: committed.stats.new_stored_bytes(),
            sha256: committed.sha256.clone(),
            contents: ContentsSummary::Files {
                files: stored_files,
                directories,
                breakdown: breakdown.finish(),
            },
            warnings: warnings.saturating_add(exec.run_warnings),
            dedup: Some(committed.stats),
        };
        let mut version = BackupVersion::record_delivered(
            new_version,
            primary.id(),
            (
                committed.stats.new_stored_bytes(),
                committed.stored_sha256.clone(),
            ),
            now,
        );
        // Encrypted for the public key of the primary (SDD §16.4): its copy is the `.age`.
        if let Some(key) = committed.key.clone() {
            version.seal_checked_copy(primary.id(), Some(key))?;
        }
        for copy in copies {
            match copy {
                DedupCopy::Stored(id, copy) => {
                    version.copy_stored(
                        id,
                        TargetRole::Copy,
                        (copy.stored_size, copy.stored_sha256.clone()),
                        now,
                    )?;
                    if copy.key.is_some() {
                        version.seal_checked_copy(id, copy.key.clone())?;
                    }
                }
                DedupCopy::Pending(id) => version.copy_pending(id, TargetRole::Copy, now)?,
                DedupCopy::Failed(id, code, message) => {
                    version.copy_failed(id, TargetRole::Copy, code, message, now)?;
                }
            }
        }
        self.d.versions.save(&mut version).await?;
        exec.scratch.committed.clear();
        // The version is registered: a failure to close the phase (bookkeeping) does not
        // make the run fail.
        if let Err(e) = self
            .complete(
                exec,
                RunPhase::Cataloging,
                committed.stats.new_stored_bytes(),
                1,
            )
            .await
        {
            tracing::warn!(version_id = %version.id(), error = ?e, "Cataloging not closed after registering the version");
        }
        Ok(version)
    }

    /// Copies the version just committed in the primary to every other destination of the
    /// plan (ADR-013 §6): each receives only the chunks it lacks (read from the primary),
    /// its segment and the tree. A destination that is not connected, busy or failing keeps
    /// the copy pending (the synchronizer delivers it later) or failed, never the run.
    async fn deliver_dedup_copies(
        &self,
        exec: &mut Exec,
        storage: &StorageDeps,
        primary: &Destination,
        target: &RepositoryPath,
        committed: &CommittedVersion,
    ) -> Result<Vec<DedupCopy>, Failure> {
        let Some(dedup) = self.dedup.clone() else {
            return Ok(Vec::new());
        };
        let plan = exec.run.plan().plan_id();
        let copies: Vec<_> = exec.run.plan().targets().copies().copied().collect();
        let total = u64::try_from(copies.len() + 1).unwrap_or(u64::MAX);
        let mut seen = HashSet::new();
        let mut outcomes = Vec::with_capacity(copies.len());
        for (i, copy) in copies.iter().enumerate() {
            let id = copy.destination();
            if !seen.insert(id) || id == primary.id() {
                continue;
            }
            let destination = match storage.ctx.destinations.get(id).await? {
                Some(d) if !d.is_removed() => d,
                _ => {
                    tracing::warn!(destination = %id, "copy skipped: the destination no longer exists");
                    continue;
                }
            };
            let now = self.now();
            if !destination.is_enabled() {
                outcomes.push(DedupCopy::Pending(id));
                continue;
            }
            let store = match storage.ctx.stores.store(&destination).await {
                Ok(store) => store,
                Err(e) if e.is_transient() => {
                    outcomes.push(DedupCopy::Pending(id));
                    continue;
                }
                Err(e) => {
                    outcomes.push(DedupCopy::Failed(
                        id,
                        e.code().to_owned(),
                        copy_failure_message(&destination, &e),
                    ));
                    continue;
                }
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                tracing::info!(destination = %id, "copy pending: destination not connected");
                exec.journal.log(
                    now,
                    "info",
                    format!(
                        "Copia incremental en {} pendiente: se entregará al volver a conectarse",
                        destination.name()
                    ),
                );
                outcomes.push(DedupCopy::Pending(id));
                continue;
            }
            // `StopAndWarn`: a copy that does not fit in the maximum space fails (SDD §6.11.3).
            if destination
                .quota()
                .is_some_and(|q| q.when_full() == arka_domain::storage::QuotaPolicy::StopAndWarn)
                && let Some(fit) = quota_fit(
                    &storage.ctx,
                    &destination,
                    committed.stats.new_stored_bytes(),
                )
                .await?
                && !fit.fits()
            {
                observe_quota(&storage.ctx, id, None, true).await;
                outcomes.push(DedupCopy::Failed(
                    id,
                    crate::storage::sync::QUOTA_REACHED.to_owned(),
                    quota_reached_message(&destination),
                ));
                continue;
            }
            let ctx = self.transfer_at(
                exec,
                RunPhase::Storing,
                0,
                Some(total),
                u64::try_from(i).unwrap_or(0),
            );
            let started = std::time::Instant::now();
            let request = ReplicateRequest {
                plan,
                tree: target.clone(),
                sha256: committed.sha256.clone(),
                lock: TargetLock::Wait(COPY_LOCK_WAIT),
            };
            match dedup.replicate(primary, &destination, request, &ctx).await {
                Ok(copy) => {
                    storage.ctx.observer.delivered(id);
                    record_speed(
                        &*storage.ctx.outbox,
                        id,
                        SpeedDirection::Write,
                        SpeedOrigin::Storing,
                        copy.stored_size,
                        crate::storage::support::elapsed_ms(started),
                        None,
                        ctx.trace().was_throttled(),
                        self.now(),
                    )
                    .await;
                    exec.journal.log(
                        self.now(),
                        "info",
                        format!(
                            "Copia incremental guardada en {}: {} fragmentos nuevos, {} ya estaban",
                            destination.name(),
                            copy.chunks_sent,
                            copy.chunks_present
                        ),
                    );
                    outcomes.push(DedupCopy::Stored(id, copy));
                }
                Err(e) if e.is_transient() => {
                    tracing::warn!(destination = %id, error = %e, "copy pending after an error");
                    exec.journal.warn(
                        self.now(),
                        "CopyPending",
                        None,
                        format!("Copia pendiente en {}: {e}", destination.name()),
                    );
                    outcomes.push(DedupCopy::Pending(id));
                }
                Err(e) => {
                    tracing::warn!(destination = %id, error = %e, "copy failed");
                    let error = e.as_store_error();
                    outcomes.push(DedupCopy::Failed(
                        id,
                        error.code().to_owned(),
                        copy_failure_message(&destination, &error),
                    ));
                }
            }
        }
        Ok(outcomes)
    }

    fn vanished(&self, exec: &mut Exec, file: &RemoteEntry, message: &str) {
        tracing::warn!(path = %file.path, "{message}");
        exec.journal
            .warn(self.now(), "FileVanished", Some(&file.relative), message);
    }

    fn unreadable(&self, exec: &mut Exec, file: &RemoteEntry, why: &str) {
        tracing::warn!(path = %file.path, error = %why, "file skipped: it cannot be read");
        exec.journal.warn(
            self.now(),
            "FileUnreadable",
            Some(&file.relative),
            format!("No se puede leer: {why}"),
        );
    }

    /// Everything of the tree but its files (SDD §12.3, format 3).
    fn tree_meta(
        &self,
        exec: &Exec,
        version_id: VersionId,
        created_at: Timestamp,
        stats: &crate::storage::dedup::WriteStats,
        ignore: &crate::ports::IgnoreReport,
    ) -> IndexMeta {
        let snapshot = exec.run.plan().clone();
        let host = self
            .index
            .as_ref()
            .map(|i| i.host.clone())
            .unwrap_or_default();
        IndexMeta {
            backup: IndexBackup {
                version_id: version_id.to_string(),
                run_id: exec.run.id().to_string(),
                created_at: Some(created_at),
                finished_at: Some(self.now()),
                kind: snapshot.source().kind().as_str().to_owned(),
                trigger: exec.run.trigger().as_str().to_owned(),
                app_version: env!("CARGO_PKG_VERSION").to_owned(),
                format_version: TREE_FORMAT_VERSION,
                compression: "zstd:3".to_owned(),
                encryption: exec
                    .primary
                    .as_ref()
                    .and_then(|(d, _)| d.encryption())
                    .map(|_| "age".to_owned()),
                original_bytes: stats.logical_bytes,
                stored_bytes: Some(stats.uploaded_bytes),
                sha256_of_content: None,
                warnings: u32::try_from(exec.journal.warnings.len()).unwrap_or(u32::MAX),
                ignored_files: ignore.ignored_files,
                ignored_bytes: ignore.ignored_bytes,
                ignored_dirs: ignore.ignored_dirs,
            },
            host,
            server: IndexServer {
                id: snapshot.server_id().to_string(),
                name: snapshot.server_name().as_str().to_owned(),
                host: snapshot.host().to_string(),
                group_name: None,
                access_kind: snapshot.access().kind().as_str().to_owned(),
                server_version: None,
                latency_ms: None,
            },
            plan: plan_row(&snapshot),
            phases: phases(&exec.run),
            tables: Vec::new(),
            objects: Vec::new(),
            warnings: exec.journal.warnings.clone(),
            log: exec.journal.log.clone(),
            ignore_files: ignore
                .files
                .iter()
                .map(|f| IndexIgnoreFile {
                    path: f.path.clone(),
                    sha256: f.sha256.clone(),
                    rules: f.rules.join("\n"),
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;

    #[test]
    fn local_sources_compare_nanoseconds() {
        assert_eq!(precision(AccessKind::Local), TimePrecision::Nanoseconds);
        assert_eq!(precision(AccessKind::Sftp), TimePrecision::Seconds);
        assert_eq!(precision(AccessKind::Ftp), TimePrecision::Coarse);
    }

    #[test]
    fn tree_names_never_collide_with_zips_or_trees() {
        let at = arka_time::utc_at(2026, 11, 26, 3, 15, 0).unwrap();
        assert_eq!(tree_name(at, &[]), "2026-11-26_031500.tree.zst");
        assert_eq!(
            tree_name(at, &["2026-11-26_031500.zip".into()]),
            "2026-11-26_031500_2.tree.zst"
        );
        assert_eq!(
            tree_name(
                at,
                &[
                    "2026-11-26_031500.tree.zst".into(),
                    "2026-11-26_031500_2.zip".into()
                ]
            ),
            "2026-11-26_031500_3.tree.zst"
        );
    }
}
