//! The backup pipeline (SDD §10.2–10.4): the heart of the application.
//!
//! ```text
//! Queued ─start─▶ Preparing → Extracting ⇉ Compressing → Verifying → Storing → Cataloging
//!                                                                               │ (recorded)
//!                                                               Retention ◀─────┘ (success)
//!                                                         │
//!            any failure / cancellation / internal error ─┴─▶ Cleanup (ALWAYS) ─▶ terminal
//! ```
//!
//! - The `BackupRun` is saved after every transition (its events reach the outbox).
//! - `Cleanup` runs as a phase of the current attempt **before** the terminal transition,
//!   because the domain only opens phases while `Running` (or `Cleanup` while `Cancelling`):
//!   success = … → Retention → Cleanup → `succeed`; failure = Cleanup → `fail` /
//!   `fail_transient`; cancellation = `cancel` → Cleanup → `cleanup_done`. Internal errors
//!   (persistence, bugs) still delete the files and try to mark the run failed.
//! - Errors are classified (transient → retry with back-off, permanent → fail). The wait is
//!   a [`Sleeper`] raced against the cancellation token.
//! - The version is built and verified in the [`StagingArea`] of this Mac; `Storing` then
//!   delivers it to the destination (ADR-011), which makes it visible atomically.
//! - Cancellation is honoured at every safe point until the version is delivered; from
//!   `Storing` on the version exists and the run completes.
//! - Files that vanish during a copy, files that cannot be read (permissions, locked by
//!   another process) and folders the listing could not read are warnings of the version,
//!   not failures (SDD §10.3).
//! - A [`PowerAssertion`](crate::ports::PowerAssertion) is held while the run executes.
//! - With an index writer ([`BackupPipeline::with_index`]) every version carries its index
//!   (SDD §12.3): the rows of every file (metadata, SHA-256 computed while compressing and
//!   status) or table, written in the staging area while the zip is built, added as the last
//!   entry of the zip (`.arka/index.sqlite`) and delivered next to it
//!   (`<version>.index.sqlite`) before the zip itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arka_domain::catalog::{BackupVersion, ContentsSummary, NewVersion, RepositoryPath};
use arka_domain::execution::{BackupRun, RunError, RunPhase, RunState, SkipReason};
use arka_domain::services::VersionNamer;
use arka_domain::shared::{ByteSize, DestinationId, RunId, Sha256, VersionId};
use arka_domain::storage::{Destination, SpeedDirection, SpeedOrigin};
use arka_domain::tasks::{
    HookFailurePolicy, HookOutcome, HookVariables, RemotePath, Source, TargetRole,
};
use arka_domain::{DomainError, DomainEvent};
use arka_time::Timestamp;
use futures::future::{Either, select};
use futures::io::{AsyncReadExt, AsyncWriteExt};
use futures::{StreamExt, pin_mut};
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::backoff::BackoffPolicy;
use super::breakdown::{BreakdownAccumulator, table_breakdown};
use super::failure::{Failure, code, insufficient_space};
use super::index_builder::{Journal, file_row, phases, plan_row, with_stats};
use super::listing_spill::{
    LISTING_BATCH, LISTING_STAGING_NAME, ListingSpillReader, ListingSpillWriter,
};
use super::manifest::{Manifest, ManifestEntries, ManifestSource};
use crate::daily::hooks::{HookRun, HookRunner};
use crate::daily::ports::{SnapshotGuard, SnapshotOutcome, SourceSnapshots};
use crate::dto::{EntryKind, PreparingStepDto};
use crate::error::AppError;
use crate::ports::{
    ArchiveError, ArchiveOptions, ArchiveWriter, Archiver, Clock, ConnectorErrorKind,
    ConnectorRegistry, Delivery, DestinationStore, DumpStats, EntryMeta, EntryStats, FileFilter,
    FileListing, INDEX_FORMAT_VERSION, INDEX_STAGING_NAME, INDEX_ZIP_ENTRY, IgnoreReport,
    IndexBackup, IndexFile, IndexFileKind, IndexFileStatus, IndexHost, IndexIgnoreFile, IndexMeta,
    IndexObject, IndexServer, IndexTable, ListingObserver, ListingProgress, OutboxWriter,
    PowerGuard, ProgressRegistry, ProgressSink, ProgressUpdate, ResolvedAccess, RunRepository,
    SecretStore, Sleeper, StagingArea, StoreError, Transfer, TransferContext, VersionIndexSink,
    VersionIndexWriter, VersionRepository,
};
use crate::storage::StorageContext;
use crate::storage::ports::mounted_volume;
use crate::storage::support::{
    Delivered, PlanRef, apply_retention, deliver, deliver_index, enforce_quota,
    next_version_estimate, observe_quota, quota_fit, quota_reached_message, record_speed,
    retention_paused,
};
use crate::storage::sync::copy_failure_message;
use crate::support::{load_run, resolve_access};

mod dedup;

/// Name of the tracing span that wraps the execution of a run (field `run_id`): the app
/// writes the events inside it to the run log.
pub const RUN_LOG_SPAN: &str = "backup_run";

/// Spanish name of a phase for the run log.
const fn phase_label(phase: RunPhase) -> &'static str {
    match phase {
        RunPhase::Preparing => "Preparación",
        RunPhase::Extracting => "Extracción",
        RunPhase::Compressing => "Compresión",
        RunPhase::Verifying => "Verificación",
        RunPhase::Storing => "Guardado",
        RunPhase::Cataloging => "Catalogación",
        RunPhase::Retention => "Retención",
        RunPhase::Cleanup => "Limpieza",
    }
}

/// The ports the pipeline uses.
#[derive(Clone)]
pub struct PipelineDeps {
    pub runs: Arc<dyn RunRepository>,
    pub versions: Arc<dyn VersionRepository>,
    pub outbox: Arc<dyn OutboxWriter>,
    pub secrets: Arc<dyn SecretStore>,
    pub connectors: Arc<ConnectorRegistry>,
    pub archiver: Arc<dyn Archiver>,
    /// Where each version is built and verified.
    pub staging: Arc<dyn StagingArea>,
    /// Where the verified version is delivered (this Mac's repository by default).
    pub destination: Arc<dyn DestinationStore>,
    pub clock: Arc<dyn Clock>,
    pub sleeper: Arc<dyn Sleeper>,
    /// Time zone of the GFS retention buckets (the Mac's, like the scheduler).
    pub calendar: Arc<dyn crate::context::FireCalendar>,
    pub progress: Arc<dyn ProgressRegistry>,
    pub power: Arc<dyn PowerGuard>,
    pub backoff: BackoffPolicy,
}

/// The index of the versions (SDD §12.3): its writer and the computer that makes the copies.
#[derive(Clone)]
struct IndexDeps {
    writer: Arc<dyn VersionIndexWriter>,
    host: IndexHost,
}

/// Destinations (ADR-011): with them, `Storing` delivers to the primary of the plan and to
/// its copies, and retention runs per destination. Without them (tests, older wiring) the
/// version goes to [`PipelineDeps::destination`] only.
#[derive(Clone)]
struct StorageDeps {
    ctx: StorageContext,
}

/// Rows of files streamed to the index in batches of this size.
pub(crate) const INDEX_BATCH: usize = 2000;
/// The `entries` list of a files manifest, written to this file of the staging area while
/// the zip is built (issue #57).
const MANIFEST_ENTRIES_STAGING_NAME: &str = "manifest.entries";

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Succeeded {
        version: VersionId,
        /// Files that vanished during the copy.
        warnings: u32,
        /// Versions deleted by retention.
        deleted: u32,
    },
    Failed(RunError),
    Cancelled,
    /// Not started: the removable volume of the source is not connected (SDD §6.3.1).
    Skipped,
}

/// The delivery of a version to one copy destination.
#[derive(Debug, Clone)]
enum CopyOutcome {
    Stored(DestinationId, Delivered),
    Pending(DestinationId),
    Failed(DestinationId, String, String),
}

/// Files touched by the current attempt, removed by `Cleanup` (the staging folder is always
/// removed).
#[derive(Default)]
struct Scratch {
    /// Delivered files whose version is not recorded yet (one per destination).
    committed: Vec<(Arc<dyn DestinationStore>, RepositoryPath)>,
    /// The index written in the staging area, still to be delivered.
    index: Option<std::path::PathBuf>,
    /// The write of a deduplicated version (ADR-013): what `Cleanup` undoes if it did not
    /// commit.
    dedup: Option<Arc<dyn crate::storage::dedup::DedupCleanup>>,
}

/// The progress of the listing of a files source, published as Preparing (SDD §10.4): the
/// files and bytes found and the folder being read.
struct ListingToProgress(Arc<dyn ProgressSink>);

impl ListingObserver for ListingToProgress {
    fn listed(&self, progress: &ListingProgress) {
        self.0.publish(ProgressUpdate {
            items_done: progress.files,
            current_item: Some(progress.current_dir.clone()),
            found_bytes: Some(progress.bytes),
            found_dirs: Some(progress.dirs),
            ..ProgressUpdate::preparing(PreparingStepDto::Listing)
        });
    }
}

/// Pipeline-wide byte progress (`RunProgressDto.bytes_*` cover the whole run).
#[derive(Debug, Default, Clone, Copy)]
struct Meter {
    /// Bytes processed by finished phases.
    base: u64,
    total: Option<u64>,
}

/// State of one execution.
struct Exec {
    run: BackupRun,
    sink: Arc<dyn ProgressSink>,
    cancel: CancellationToken,
    scratch: Scratch,
    meter: Meter,
    /// Set right before the delivery of the version: from then on the attempt is never
    /// abandoned (a version must not be left half-recorded).
    committing: Arc<AtomicBool>,
    /// Warnings and log of the attempt, for the index.
    journal: Journal,
    /// Where the removable volume of the source is mounted now (SDD §6.3.1).
    source_root: Option<RemotePath>,
    /// The primary destination and its store, checked in `Preparing`.
    primary: Option<(Destination, Arc<dyn DestinationStore>)>,
    /// The script before the copy ran in this attempt: the one after must run too
    /// (SDD §10.12).
    hook_before_ran: bool,
    /// The snapshot of the local volume being read (released by `Cleanup`).
    snapshot: Option<SnapshotGuard>,
    /// Warnings of the attempt that are not about a file (a failed script before the copy):
    /// they count as warnings of the version too.
    run_warnings: u32,
    /// Containers paused for the copy of a Docker volume (RF-58), with the Docker access
    /// that paused them: always resumed, also when the attempt fails or is abandoned.
    paused: Vec<PausedContainer>,
}

/// A container paused (or maybe paused) for the copy of a Docker volume (RF-58).
struct PausedContainer {
    /// The Docker access that paused it.
    conn: ResolvedAccess,
    id: String,
    name: String,
    /// `false` while the pause request has not answered (the attempt may be abandoned in
    /// the middle of it) or when it failed in a way that may still have paused it: the
    /// container is resumed anyway, and a failure to resume it is not a warning.
    confirmed: bool,
}

/// What Preparing found.
enum Work {
    Database {
        dumper: Arc<dyn crate::ports::DatabaseDumper>,
        estimate: ByteSize,
    },
    Files {
        source: Arc<dyn crate::ports::FileSource>,
        /// The listing, spilled to a temporary row file of the staging area while the
        /// source was walked (issue #57): never a `Vec<RemoteEntry>` of the whole tree.
        listing: ListingSpill,
        /// Files found.
        files: u64,
        directories: u64,
        total: u64,
        /// Paths the listing could not read (warnings of the version).
        skipped: u32,
        /// What the ignore files of the source did (SDD §6.3.2).
        ignore: IgnoreReport,
    },
}

/// A files listing written to `staging/<run>/listing.rows`.
struct ListingSpill {
    path: std::path::PathBuf,
}

/// What the content of a version adds to its index (the rows are already in the sink).
struct IndexContent {
    tables: Vec<IndexTable>,
    objects: Vec<IndexObject>,
    server_version: Option<String>,
    original: u64,
    /// SHA-256 of the `.sql` (database versions); files versions leave it to the writer.
    content_sha256: Option<String>,
    /// The ignore files applied (files versions).
    ignore: Option<IgnoreReport>,
}

/// The index being written while the version is compressed (issue #57): rows go to the
/// sink in batches of [`INDEX_BATCH`], never as one `Vec<IndexFile>` of the whole tree.
#[derive(Default)]
struct IndexBuild {
    sink: Option<Box<dyn VersionIndexSink>>,
    path: Option<std::path::PathBuf>,
    pending: Vec<IndexFile>,
    rows: u64,
}

impl IndexBuild {
    /// Creates the index of the staging area, or an empty (disabled) builder.
    async fn create(pipeline: &BackupPipeline, run_id: RunId) -> Result<Self, Failure> {
        let Some(index) = &pipeline.index else {
            return Ok(Self::default());
        };
        let path = pipeline.d.staging.path(run_id, INDEX_STAGING_NAME).await?;
        let sink = index.writer.create(&path).await?;
        Ok(Self {
            sink: Some(sink),
            path: Some(path),
            pending: Vec::with_capacity(INDEX_BATCH),
            rows: 0,
        })
    }

    const fn is_enabled(&self) -> bool {
        self.sink.is_some()
    }

    fn add(&mut self, row: IndexFile) {
        self.rows = self.rows.saturating_add(1);
        self.pending.push(row);
    }

    async fn flush_if_full(&mut self) -> Result<(), Failure> {
        if self.pending.len() >= INDEX_BATCH {
            self.flush().await?;
        }
        Ok(())
    }

    async fn flush(&mut self) -> Result<(), Failure> {
        let Some(sink) = self.sink.as_mut() else {
            self.pending.clear();
            return Ok(());
        };
        if !self.pending.is_empty() {
            sink.add_files(std::mem::take(&mut self.pending)).await?;
        }
        Ok(())
    }

    /// Completes the compressed sizes, writes the remaining rows and the tables, and adds
    /// the index to the zip as its last entry.
    async fn finish(
        mut self,
        pipeline: &BackupPipeline,
        exec: &mut Exec,
        writer: &mut dyn ArchiveWriter,
        version_id: VersionId,
        created_at: Timestamp,
        content: IndexContent,
    ) -> Result<(), Failure> {
        let Some(mut sink) = self.sink.take() else {
            return Ok(());
        };
        let Some(path) = self.path.take() else {
            return Err(Failure::Internal(AppError::Internal(
                "index sink without a file".into(),
            )));
        };
        let run_id = exec.run.id();
        let sizes: Vec<(String, u64)> = writer.entry_sizes().await?;
        let stored_bytes = (!sizes.is_empty()).then(|| {
            sizes
                .iter()
                .filter(|(name, _)| name.as_str() != "manifest.json")
                .map(|(_, b)| *b)
                .sum()
        });
        if !self.pending.is_empty() {
            sink.add_files(std::mem::take(&mut self.pending)).await?;
        }
        sink.set_stored_sizes(&sizes).await?;
        let snapshot = exec.run.plan().clone();
        let options = snapshot.options();
        exec.journal
            .log(pipeline.now(), "info", "Índice: escribiendo");
        let IndexContent {
            tables,
            objects,
            server_version,
            original,
            content_sha256,
            ignore,
        } = content;
        let meta = IndexMeta {
            backup: IndexBackup {
                version_id: version_id.to_string(),
                run_id: run_id.to_string(),
                created_at: Some(created_at),
                finished_at: Some(pipeline.now()),
                kind: snapshot.source().kind().as_str().to_owned(),
                trigger: exec.run.trigger().as_str().to_owned(),
                app_version: env!("CARGO_PKG_VERSION").to_owned(),
                format_version: INDEX_FORMAT_VERSION,
                compression: format!(
                    "{}:{}",
                    options.compression().as_str(),
                    options.level().get()
                ),
                encryption: None,
                original_bytes: original,
                stored_bytes,
                sha256_of_content: content_sha256,
                warnings: u32::try_from(exec.journal.warnings.len()).unwrap_or(u32::MAX),
                ignored_files: ignore.as_ref().map_or(0, |i| i.ignored_files),
                ignored_bytes: ignore.as_ref().map_or(0, |i| i.ignored_bytes),
                ignored_dirs: ignore.as_ref().map_or(0, |i| i.ignored_dirs),
            },
            host: pipeline
                .index
                .as_ref()
                .map(|i| i.host.clone())
                .unwrap_or_default(),
            server: IndexServer {
                id: snapshot.server_id().to_string(),
                name: snapshot.server_name().as_str().to_owned(),
                host: snapshot.host().to_string(),
                group_name: None,
                access_kind: snapshot.access().kind().as_str().to_owned(),
                server_version,
                latency_ms: None,
            },
            plan: plan_row(&snapshot),
            phases: phases(&exec.run),
            tables,
            objects,
            warnings: exec.journal.warnings.clone(),
            log: exec.journal.log.clone(),
            ignore_files: ignore
                .map(|i| {
                    i.files
                        .into_iter()
                        .map(|f| IndexIgnoreFile {
                            path: f.path,
                            sha256: f.sha256,
                            rules: f.rules.join("\n"),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        };
        let bytes = sink.finish(meta).await?;
        tracing::info!(rows = self.rows, bytes, "version index written");
        let index = pipeline.index.as_ref().ok_or_else(|| {
            Failure::Internal(AppError::Internal("index writer disappeared".into()))
        })?;
        let reader = index.writer.open(&path).await?;
        let ctx = TransferContext::detached(exec.cancel.clone());
        let meta = EntryMeta {
            size: Some(bytes),
            modified: Some(pipeline.now()),
            unix_mode: Some(0o644),
        };
        writer
            .add_entry(INDEX_ZIP_ENTRY, meta, reader, &ctx)
            .await?;
        exec.scratch.index = Some(path);
        Ok(())
    }
}

/// Result of Extracting + Compressing.
struct Packed {
    original: ByteSize,
    uncompressed_entries: ByteSize,
    stored: ByteSize,
    contents: ContentsSummary,
    warnings: u32,
}

/// Closes the progress registration of a run when the execution ends (even on panic).
struct Registration<'a> {
    registry: &'a dyn ProgressRegistry,
    run: RunId,
}

impl Drop for Registration<'_> {
    fn drop(&mut self) {
        self.registry.close(self.run);
    }
}

/// Executes queued runs. One instance is shared by the executor's workers.
pub struct BackupPipeline {
    d: PipelineDeps,
    index: Option<IndexDeps>,
    storage: Option<StorageDeps>,
    /// Runs the scripts before and after the copy (SDD §10.12).
    hooks: Option<HookRunner>,
    /// Snapshots of local volumes (VSS on Windows, SDD §11.7).
    snapshots: Option<Arc<dyn SourceSnapshots>>,
    /// Where pausing and resuming containers for a volume copy is audited (RF-58).
    container_audit: Option<Arc<dyn crate::containers::ports::ContainerInventoryRepository>>,
    /// The deduplicated repositories (ADR-013): the plans in incremental mode.
    dedup: Option<Arc<dyn crate::storage::dedup::DedupRepositories>>,
}

impl BackupPipeline {
    #[must_use]
    pub const fn new(deps: PipelineDeps) -> Self {
        Self {
            d: deps,
            index: None,
            storage: None,
            hooks: None,
            snapshots: None,
            container_audit: None,
            dedup: None,
        }
    }

    /// Files plans in incremental mode write their versions to the deduplicated repository
    /// of their primary destination (ADR-013, SDD §10.15). Without it (or without
    /// destinations) they fail with a clear message.
    #[must_use]
    pub fn with_dedup(
        mut self,
        repositories: Arc<dyn crate::storage::dedup::DedupRepositories>,
    ) -> Self {
        self.dedup = Some(repositories);
        self
    }

    /// Pausing and resuming the containers of a copied Docker volume stays in the activity
    /// (`ContainerActionPerformed` of their inventory, RF-58).
    #[must_use]
    pub fn with_container_audit(
        mut self,
        inventories: Arc<dyn crate::containers::ports::ContainerInventoryRepository>,
    ) -> Self {
        self.container_audit = Some(inventories);
        self
    }

    /// Delivers every version to the destinations of its plan (ADR-011, SDD §10.2).
    #[must_use]
    pub fn with_storage(mut self, storage: StorageContext) -> Self {
        self.storage = Some(StorageDeps { ctx: storage });
        self
    }

    /// Local file sources are read from a snapshot of their volume when the system offers
    /// one (VSS on Windows, SDD §11.7), released in `Cleanup`.
    #[must_use]
    pub fn with_snapshots(mut self, snapshots: Arc<dyn SourceSnapshots>) -> Self {
        self.snapshots = Some(snapshots);
        self
    }

    /// The scripts before and after each copy run through `runner` (SDD §10.12). Without
    /// it, plans with scripts fail at the end of `Preparing`.
    #[must_use]
    pub fn with_hooks(mut self, runner: HookRunner) -> Self {
        self.hooks = Some(runner);
        self
    }

    /// Every version gets its index (SDD §12.3), written with `writer`; `host` is the
    /// computer that makes the copies.
    #[must_use]
    pub fn with_index(mut self, writer: Arc<dyn VersionIndexWriter>, host: IndexHost) -> Self {
        self.index = Some(IndexDeps { writer, host });
        self
    }

    fn now(&self) -> Timestamp {
        self.d.clock.now()
    }

    /// Runs a `Queued` run to a terminal state. `Err` only for internal errors (after a
    /// best-effort cleanup and marking the run failed).
    pub async fn execute(
        &self,
        run_id: RunId,
        cancel: CancellationToken,
    ) -> Result<RunOutcome, AppError> {
        let mut run = load_run(&*self.d.runs, run_id).await?;
        if run.state() != RunState::Queued {
            return Err(DomainError::InvalidTransition {
                from: run.state().as_str(),
                action: "execute",
            }
            .into());
        }
        if cancel.is_cancelled() {
            run.cancel(self.now())?;
            self.d.runs.save(&mut run).await?;
            return Ok(RunOutcome::Cancelled);
        }
        let source_root = match self.source_root(&run) {
            Ok(root) => root,
            Err(()) => {
                tracing::info!(run_id = %run_id, "source volume not connected: run skipped");
                run.skip(SkipReason::SourceVolumeAbsent, self.now())?;
                self.d.runs.save(&mut run).await?;
                return Ok(RunOutcome::Skipped);
            }
        };
        let _power = self.d.power.hold("Arka: copia de seguridad en curso");
        let (plan, server) = (run.plan().plan_id(), run.plan().server_id());
        let sink = self.d.progress.open(run_id, plan, server);
        let _registration = Registration {
            registry: &*self.d.progress,
            run: run_id,
        };
        let mut exec = Exec {
            run,
            sink,
            cancel,
            scratch: Scratch::default(),
            meter: Meter::default(),
            committing: Arc::new(AtomicBool::new(false)),
            journal: Journal::default(),
            source_root,
            primary: None,
            hook_before_ran: false,
            snapshot: None,
            run_warnings: 0,
            paused: Vec::new(),
        };
        // Every event inside this span goes to the run log (`runs/<run_id>.log`).
        let span = tracing::info_span!(RUN_LOG_SPAN, run_id = %run_id);
        let driven = self.drive(&mut exec).instrument(span.clone()).await;
        let _entered = span.enter();
        match driven {
            Ok(outcome) => {
                tracing::info!(run_id = %run_id, outcome = ?outcome, "run finished");
                Ok(outcome)
            }
            Err(e) => {
                tracing::error!(run_id = %run_id, error = %e, "run aborted by an internal error");
                self.abort_internal(&mut exec, &e).await;
                Err(e)
            }
        }
    }

    /// Where the removable volume of the source is mounted now: `Err` if it is not, `None`
    /// when the source is not on a removable volume.
    fn source_root(&self, run: &BackupRun) -> Result<Option<RemotePath>, ()> {
        let (Some(volume), Some(storage)) = (run.plan().source().volume(), &self.storage) else {
            return Ok(None);
        };
        let info = mounted_volume(&*storage.ctx.volumes, volume.uuid()).ok_or(())?;
        // Joined in the `RemotePath` form (`/E:/Fotos` on Windows), never with the native
        // separator: a native join would leave a `\` inside a segment.
        let mount = RemotePath::new(info.mount_point.to_string_lossy()).map_err(|_| ())?;
        let mut root = mount.as_str().trim_end_matches('/').to_owned();
        for segment in volume
            .relative_root()
            .as_str()
            .split('/')
            .filter(|s| !s.is_empty())
        {
            root.push('/');
            root.push_str(segment);
        }
        if root.is_empty() {
            root.push('/');
        }
        RemotePath::new(root).map(Some).map_err(|_| ())
    }

    async fn drive(&self, exec: &mut Exec) -> Result<RunOutcome, AppError> {
        exec.run.start(self.now())?;
        self.save(exec).await?;
        loop {
            exec.sink.begin_attempt(exec.run.attempt());
            exec.scratch = Scratch::default();
            exec.meter = Meter::default();
            exec.journal = Journal::default();
            exec.committing.store(false, Ordering::SeqCst);
            exec.hook_before_ran = false;
            exec.run_warnings = 0;
            // A panic of the attempt still resumes the paused containers before going on
            // to the executor, which marks the run as failed.
            let attempt = match futures::FutureExt::catch_unwind(std::panic::AssertUnwindSafe(
                self.attempt_guarded(exec),
            ))
            .await
            {
                Ok(attempt) => attempt,
                Err(payload) => {
                    self.resume_paused(exec).await;
                    std::panic::resume_unwind(payload);
                }
            };
            // Paused containers are resumed whatever happened (RF-58).
            self.resume_paused(exec).await;
            // The script after the copy runs whenever the one before ran, also when the copy
            // failed or was cancelled (a "maintenance mode" never stays on).
            if exec.hook_before_ran {
                let outcome = match &attempt {
                    Ok(_) => HookOutcome::Succeeded,
                    Err(Failure::Cancelled) => HookOutcome::Cancelled,
                    Err(_) if exec.cancel.is_cancelled() => HookOutcome::Cancelled,
                    Err(_) => HookOutcome::Failed,
                };
                self.after_hook(exec, outcome).await;
            }
            let error = match attempt {
                Ok(version) => return self.finish_success(exec, &version).await,
                Err(Failure::Internal(e)) => return Err(e),
                Err(Failure::Cancelled) => return self.finish_cancelled(exec).await,
                // An error raised while cancelling is a consequence of the cancellation.
                Err(Failure::Run(_)) if exec.cancel.is_cancelled() => {
                    return self.finish_cancelled(exec).await;
                }
                Err(Failure::Run(error)) => error,
            };
            tracing::warn!(run_id = %exec.run.id(), attempt = exec.run.attempt(), error = %error, "attempt failed");
            self.cleanup_phase(exec).await?;
            if !(error.is_transient() && exec.run.has_retries_left()) {
                exec.run.fail(error.clone(), self.now())?;
                self.save(exec).await?;
                return Ok(RunOutcome::Failed(error));
            }
            exec.run.fail_transient(error, self.now())?;
            self.save(exec).await?;
            let delay = self.d.backoff.delay(exec.run.id(), exec.run.attempt());
            if self.wait_or_cancel(delay, &exec.cancel).await {
                // Retrying → Cancelling → Cancelled (cleanup already ran for this attempt).
                exec.run.cancel(self.now())?;
                self.save(exec).await?;
                exec.run.cleanup_done(self.now())?;
                self.save(exec).await?;
                return Ok(RunOutcome::Cancelled);
            }
            exec.run.retry(self.now())?;
            tracing::info!(
                attempt = exec.run.attempt(),
                "Se reinicia la copia desde el principio"
            );
            self.save(exec).await?;
        }
    }

    /// [`Self::attempt`], abandoned (dropped) when the run is cancelled or `run_timeout`
    /// expires, even if a connector is stuck and never observes the token. `Cleanup` then
    /// removes whatever the attempt left. Once the commit started, the attempt always ends
    /// normally.
    async fn attempt_guarded(&self, exec: &mut Exec) -> Result<BackupVersion, Failure> {
        let committing = exec.committing.clone();
        let cancel = exec.cancel.clone();
        let limit = exec.run.plan().options().run_timeout();
        let attempt = self.attempt(exec);
        pin_mut!(attempt);
        let timer = async {
            match limit {
                Some(limit) => self.d.sleeper.sleep(limit).await,
                None => futures::future::pending::<()>().await,
            }
        };
        pin_mut!(timer);
        let cancelled = cancel.cancelled();
        pin_mut!(cancelled);
        let stop = select(timer, cancelled);
        let (outcome, attempt) = match select(attempt, stop).await {
            Either::Left((result, _)) => return result,
            Either::Right((Either::Left(((), _)), attempt)) => (
                Failure::Run(RunError::transient(
                    code("Timeout"),
                    format!(
                        "La copia superó el tiempo máximo ({} min) y se interrumpió",
                        limit.map_or(0, |l| l.as_secs() / 60)
                    ),
                )),
                attempt,
            ),
            Either::Right((Either::Right(((), _)), attempt)) => (Failure::Cancelled, attempt),
        };
        if committing.load(Ordering::SeqCst) {
            return attempt.await;
        }
        tracing::warn!(outcome = ?outcome, "attempt abandoned");
        Err(outcome)
    }

    /// One attempt, from Preparing to Cataloging. Returns the recorded version.
    async fn attempt(&self, exec: &mut Exec) -> Result<BackupVersion, Failure> {
        let snapshot = exec.run.plan().clone();
        let run_id = exec.run.id();

        // --- Preparing --------------------------------------------------------------------
        self.begin(exec, RunPhase::Preparing).await?;
        check(exec)?;
        exec.sink
            .publish(ProgressUpdate::preparing(PreparingStepDto::Connecting));
        let conn = resolve_access(
            &*self.d.secrets,
            snapshot.server_id(),
            snapshot.host(),
            snapshot.access(),
            snapshot.options().connect_timeout(),
        )
        .await?;
        let conn = crate::support::with_source_container(&*self.d.secrets, conn, snapshot.source())
            .await?;
        // A SQLite source is read where its file is now (a removable volume moves).
        let conn = match snapshot.source().sqlite_file() {
            Some(file) => conn.with_sqlite_file(
                exec.source_root
                    .clone()
                    .unwrap_or_else(|| file.path().clone()),
            ),
            None => conn,
        };
        // A Docker volume is read over the SSH login of the Docker access (RF-58).
        let conn = match snapshot.source().docker_volume() {
            Some(volume) => self.open_docker_volume(exec, conn, volume).await?,
            None => conn,
        };
        self.snapshot_source(exec, snapshot.source()).await;
        // This run reads its local source from its own snapshot, never from another's.
        let conn = match &exec.snapshot {
            Some(guard) => conn.reading_through(guard),
            None => conn,
        };
        let listed_at = self.now();
        let work = self.prepare(exec, &conn, snapshot.source()).await?;
        // An incremental plan (ADR-013): the rest of the attempt is another content.
        if snapshot.options().format().is_dedup() && matches!(work, Work::Files { .. }) {
            return self.attempt_dedup(exec, &conn, work, listed_at).await;
        }
        let (needed, items) = match &work {
            Work::Database { estimate, .. } => (*estimate, 0),
            Work::Files { files, total, .. } => (ByteSize::new(*total), *files),
        };
        // The destination first: an unreachable destination is the clearer error.
        exec.sink.publish(match &work {
            Work::Files {
                total, directories, ..
            } => ProgressUpdate {
                items_done: items,
                found_bytes: Some(*total),
                found_dirs: Some(*directories),
                ..ProgressUpdate::preparing(PreparingStepDto::CheckingDestination)
            },
            Work::Database { .. } => {
                ProgressUpdate::preparing(PreparingStepDto::CheckingDestination)
            }
        });
        let free = match &self.storage {
            Some(storage) => self.prepare_primary(exec, storage, needed).await?,
            None => self.d.destination.free_space().await?,
        };
        let free = free.min(self.d.staging.free_space().await?);
        if needed > free {
            return Err(insufficient_space(needed.saturating_sub(free)));
        }
        let deliveries = 1u64.saturating_add(snapshot.targets().copies().count() as u64);
        // Until ZIP close assume no compression: one SHA pass, one CRC pass and one
        // delivery per destination, in addition to the source reads.
        exec.meter.total = Some(match &work {
            Work::Database { estimate, .. } => estimate.bytes().saturating_mul(4 + deliveries),
            Work::Files { total, .. } => total.saturating_mul(3 + deliveries),
        });
        // The script before the copy, at the end of Preparing (SDD §10.12).
        self.before_hook(exec).await?;
        check(exec)?;
        self.complete(exec, RunPhase::Preparing, needed, items)
            .await?;
        check(exec)?;

        // --- Target ----------------------------------------------------------------------
        let created_at = self.now();
        let existing: Vec<String> = self
            .d
            .versions
            .list_by_plan(snapshot.plan_id())
            .await?
            .iter()
            .map(|v| v.file().file_name().to_owned())
            .collect();
        let target = RepositoryPath::in_subdir(
            snapshot.repo_subdir(),
            &VersionNamer::name(created_at, &existing),
        )?;
        let version_id = VersionId::new();
        let zip_path = self.d.staging.path(run_id, target.file_name()).await?;
        let options = ArchiveOptions {
            method: snapshot.options().compression(),
            level: snapshot.options().level(),
        };

        // --- Extracting + Compressing ------------------------------------------------------
        let packed = match work {
            Work::Database { dumper, .. } => {
                let Source::Database {
                    database,
                    selection,
                    ..
                } = snapshot.source()
                else {
                    return Err(Failure::Internal(AppError::Internal(
                        "database work for a file source".into(),
                    )));
                };
                let sql_name = dumper.dump_file_name(database);
                self.begin(exec, RunPhase::Extracting).await?;
                let mut out = self.d.staging.writer(run_id, &sql_name).await?;
                let ctx = self.transfer(exec, RunPhase::Extracting, 0, None);
                let stats = dumper
                    .dump(&conn, database, selection, &mut *out, &ctx)
                    .await?;
                out.close().await?;
                drop(out);
                check(exec)?;
                let dump_warnings = u32::try_from(stats.warnings.len()).unwrap_or(u32::MAX);
                for warning in &stats.warnings {
                    tracing::warn!(code = %warning.code, "{}", warning.message);
                    let now = self.now();
                    exec.journal
                        .warn(now, &warning.code, None, warning.message.clone());
                }
                exec.meter.base = stats.bytes;
                exec.meter.total = Some(stats.bytes.saturating_mul(4 + deliveries));
                self.complete(
                    exec,
                    RunPhase::Extracting,
                    ByteSize::new(stats.bytes),
                    u64::from(stats.tables),
                )
                .await?;

                self.begin(exec, RunPhase::Compressing).await?;
                let mut writer = self.d.archiver.begin(&zip_path, &options).await?;
                let reader = self.d.staging.reader(run_id, &sql_name).await?;
                let entry = format!("db/{sql_name}");
                let ctx = self.transfer(exec, RunPhase::Compressing, 0, Some(1));
                let meta = EntryMeta {
                    size: Some(stats.bytes),
                    ..EntryMeta::default()
                };
                let entry_stats = writer.add_entry(&entry, meta, reader, &ctx).await?;
                check(exec)?;
                let excluded: Vec<String> = selection
                    .exclude_data()
                    .iter()
                    .map(ToString::to_string)
                    .collect();
                let manifest = Manifest {
                    run_id,
                    plan: &snapshot,
                    created_at,
                    source: ManifestSource::Database {
                        engine: stats.engine,
                        server_version: &stats.server_version,
                        database: database.as_str(),
                        tables: stats.tables,
                        rows: stats.rows,
                        excluded_data: excluded.clone(),
                        per_table: &stats.per_table,
                    },
                    options,
                    entries: &[(entry.clone(), stats.bytes)],
                };
                writer
                    .add_bytes("manifest.json", manifest.to_json())
                    .await?;
                let content = db_index_content(database.as_str(), &entry, &entry_stats, &stats);
                let mut index = IndexBuild::create(self, run_id).await?;
                if index.is_enabled() {
                    index.add(content.row);
                }
                index
                    .finish(
                        self,
                        exec,
                        &mut *writer,
                        version_id,
                        created_at,
                        content.content,
                    )
                    .await?;
                let summary = writer.finish().await?;
                exec.meter.base = stats.bytes.saturating_mul(2);
                self.complete(
                    exec,
                    RunPhase::Compressing,
                    summary.stored_size,
                    summary.entries,
                )
                .await?;
                Packed {
                    original: ByteSize::new(stats.bytes),
                    uncompressed_entries: summary.original_size,
                    stored: summary.stored_size,
                    contents: ContentsSummary::Database {
                        tables: stats.tables,
                        rows: stats.rows,
                        excluded_data: excluded,
                        server_version: Some(stats.server_version.clone())
                            .filter(|v| !v.trim().is_empty()),
                        breakdown: table_breakdown(&stats.per_table),
                    },
                    warnings: dump_warnings,
                }
            }
            Work::Files {
                source,
                listing,
                files,
                directories,
                skipped,
                ignore,
                ..
            } => {
                self.pack_files(
                    exec,
                    &conn,
                    &*source,
                    &listing,
                    (files, directories, skipped),
                    ignore,
                    &zip_path,
                    options,
                    (version_id, created_at),
                )
                .await?
            }
        };
        // The copy of a Docker volume is done: its containers can go on (RF-58).
        self.resume_paused(exec).await;
        check(exec)?;

        // --- Verifying -------------------------------------------------------------------
        let verified_base = exec
            .meter
            .base
            .saturating_add(packed.stored.bytes())
            .saturating_add(packed.uncompressed_entries.bytes());
        let estimated_bytes = exec.meter.total;
        exec.meter.total =
            Some(verified_base.saturating_add(packed.stored.bytes().saturating_mul(deliveries)));
        tracing::info!(?estimated_bytes, measured_bytes = ?exec.meter.total, "ZIP cerrado: se actualiza el trabajo de verificación y entrega");
        self.begin(exec, RunPhase::Verifying).await?;
        let ctx = self.transfer(exec, RunPhase::Verifying, 0, None);
        let verified = self.d.archiver.verify(&zip_path, &ctx).await?;
        exec.meter.base = verified_base;
        self.complete(exec, RunPhase::Verifying, verified.size, verified.entries)
            .await?;
        check(exec)?;

        // --- Storing ---------------------------------------------------------------------
        self.begin(exec, RunPhase::Storing).await?;
        check(exec)?; // Last cancellation point: after the delivery the version exists.
        exec.committing.store(true, Ordering::SeqCst);
        let (primary_id, primary_stored, primary_key, copies) = if let Some(storage) = &self.storage
        {
            self.store_all(exec, storage, &zip_path, &target, &verified.sha256)
                .await?
        } else {
            self.store_index(exec, &target).await;
            let ctx = self.transfer(exec, RunPhase::Storing, 0, Some(1));
            let stored = self
                .d
                .destination
                .store(&zip_path, &target, &verified.sha256, Delivery::Move, &ctx)
                .await?;
            exec.scratch
                .committed
                .push((self.d.destination.clone(), stored.path.clone()));
            (
                None,
                (stored.size, verified.sha256.clone()),
                None,
                Vec::new(),
            )
        };
        let stored_size = primary_stored.0;
        exec.meter.base = copies.iter().fold(
            verified_base.saturating_add(stored_size.bytes()),
            |done, copy| match copy {
                CopyOutcome::Stored(_, stored) => done.saturating_add(stored.size.bytes()),
                _ => done,
            },
        );
        exec.meter.total = Some(exec.meter.base);
        let delivered = 1 + copies
            .iter()
            .filter(|c| matches!(c, CopyOutcome::Stored(..)))
            .count();
        self.complete(
            exec,
            RunPhase::Storing,
            stored_size,
            u64::try_from(delivered).unwrap_or(u64::MAX),
        )
        .await?;

        // --- Cataloging ------------------------------------------------------------------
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
            original_size: packed.original,
            stored_size,
            sha256: verified.sha256,
            contents: packed.contents,
            warnings: packed.warnings.saturating_add(exec.run_warnings),
            dedup: None,
        };
        let mut version = match primary_id {
            Some(primary) => {
                let mut version =
                    BackupVersion::record_delivered(new_version, primary, primary_stored, now);
                if primary_key.is_some() {
                    version.seal_checked_copy(primary, primary_key)?;
                }
                version
            }
            None => BackupVersion::record(new_version, now),
        };
        for copy in copies {
            match copy {
                CopyOutcome::Stored(dest, delivered) => {
                    version.copy_stored(dest, TargetRole::Copy, delivered.stored(), now)?;
                    if delivered.key.is_some() {
                        version.seal_checked_copy(dest, delivered.key)?;
                    }
                }
                CopyOutcome::Pending(dest) => version.copy_pending(dest, TargetRole::Copy, now)?,
                CopyOutcome::Failed(dest, code, message) => {
                    version.copy_failed(dest, TargetRole::Copy, code, message, now)?;
                }
            }
        }
        self.d.versions.save(&mut version).await?;
        exec.scratch.committed.clear();
        // The version is registered: a failure to close the phase (bookkeeping) does not
        // make the run fail.
        if let Err(e) = self
            .complete(exec, RunPhase::Cataloging, stored_size, 1)
            .await
        {
            tracing::warn!(version_id = %version.id(), error = ?e, "Cataloging not closed after registering the version");
        }
        Ok(version)
    }

    /// Preparing for each kind of source: estimate the dump or list the tree.
    async fn prepare(
        &self,
        exec: &mut Exec,
        conn: &ResolvedAccess,
        source: &Source,
    ) -> Result<Work, Failure> {
        match source {
            Source::Database {
                access,
                database,
                selection,
                ..
            } => {
                let dumper = self.d.connectors.dumper(*access)?;
                exec.sink.publish(ProgressUpdate::preparing(
                    PreparingStepDto::EstimatingDatabase,
                ));
                let estimate = dumper.estimate(conn, database, selection).await?;
                Ok(Work::Database { dumper, estimate })
            }
            Source::Files {
                access,
                root,
                include,
                exclude,
                follow_symlinks,
                selection,
                docker_volume,
                ..
            } => {
                // A Docker volume is listed with the files access built from Docker.
                let kind = if docker_volume.is_some() {
                    conn.kind()
                } else {
                    *access
                };
                let source = self.d.connectors.file_source(kind)?;
                let filter = FileFilter {
                    include: include.clone(),
                    exclude: exclude.clone(),
                    follow_symlinks: *follow_symlinks,
                    ignore: *selection,
                };
                // A removable source is read where its volume is mounted now.
                let root = exec.source_root.clone().unwrap_or_else(|| root.clone());
                exec.sink.publish(ProgressUpdate {
                    current_item: Some(root.as_str().to_owned()),
                    ..ProgressUpdate::preparing(PreparingStepDto::Listing)
                });
                let observer = Arc::new(ListingToProgress(Arc::clone(&exec.sink)));
                let FileListing {
                    entries: mut stream,
                    ignore,
                } = source
                    .list_observed(conn, &root, &filter, &exec.cancel, observer)
                    .await?;
                let run_id = exec.run.id();
                let listing_path = self.d.staging.path(run_id, LISTING_STAGING_NAME).await?;
                let listing_sink = self.d.staging.writer(run_id, LISTING_STAGING_NAME).await?;
                let mut spill = ListingSpillWriter::new(listing_sink);
                let (mut files, mut directories, mut total) = (0u64, 0u64, 0u64);
                let mut skipped = 0u32;
                let mut batch = Vec::with_capacity(LISTING_BATCH);
                self.journal_ignore(exec, &ignore);
                skipped = skipped
                    .saturating_add(u32::try_from(ignore.warnings.len()).unwrap_or(u32::MAX));
                while let Some(entry) = stream.next().await {
                    check(exec)?;
                    let entry = match entry {
                        Ok(entry) => entry,
                        Err(e) if is_listing_warning(&e) => {
                            tracing::warn!(error = %e, "path skipped: the listing could not read it");
                            exec.journal.warn(
                                self.now(),
                                "ListingSkipped",
                                None,
                                format!("El listado no pudo leer una ruta: {}", e.message),
                            );
                            skipped = skipped.saturating_add(1);
                            continue;
                        }
                        Err(e) => return Err(e.into()),
                    };
                    match entry.kind {
                        EntryKind::Directory => directories = directories.saturating_add(1),
                        EntryKind::File => {
                            total = total.saturating_add(entry.size);
                            files = files.saturating_add(1);
                        }
                        EntryKind::Symlink => {
                            tracing::debug!(path = %entry.path, "symlink skipped");
                        }
                    }
                    batch.push(entry);
                    if batch.len() >= LISTING_BATCH {
                        spill.add(&batch).await?;
                        batch.clear();
                    }
                }
                if !batch.is_empty() {
                    spill.add(&batch).await?;
                }
                let spilled = spill.finish().await?;
                tracing::debug!(
                    path = %listing_path.display(),
                    entries = spilled,
                    "file listing spilled to the staging area"
                );
                Ok(Work::Files {
                    source,
                    listing: ListingSpill { path: listing_path },
                    files,
                    directories,
                    total,
                    skipped,
                    ignore,
                })
            }
        }
    }

    /// Locates a Docker volume (its real mount point becomes the root of the copy), pauses
    /// its running containers when the plan asks for it, and returns the files access to
    /// read it with (SFTP with the SSH login of Docker, or this Mac).
    async fn open_docker_volume(
        &self,
        exec: &mut Exec,
        conn: ResolvedAccess,
        volume: &arka_domain::tasks::DockerVolumeSource,
    ) -> Result<ResolvedAccess, Failure> {
        let volumes = self.d.connectors.docker_volumes()?;
        let info = volumes.locate(&conn, volume.name().as_str()).await?;
        let root = RemotePath::new(&info.mountpoint).map_err(|e| {
            Failure::Run(RunError::permanent(
                code("DockerVolumeNotLocal"),
                format!(
                    "El volumen {} no tiene una carpeta en el servidor ({}): {e}",
                    volume.name(),
                    info.mountpoint
                ),
            ))
        })?;
        let files = conn.docker_files_access().ok_or_else(|| {
            Failure::Internal(AppError::Internal(
                "a Docker volume needs the resolved SSH login of the Docker access".into(),
            ))
        })?;
        tracing::info!(volume = %volume.name(), mountpoint = %info.mountpoint, "docker volume located");
        exec.source_root = Some(root);
        if volume.pause_containers() {
            for user in info.users.iter().filter(|u| u.is_running()) {
                check(exec)?;
                // Tracked before asking: if the attempt is abandoned while Docker answers,
                // the container is still resumed.
                exec.paused.push(PausedContainer {
                    conn: conn.clone(),
                    id: user.id.clone(),
                    name: user.name.clone(),
                    confirmed: false,
                });
                let result = volumes.set_paused(&conn, &user.id, true).await;
                self.audit_pause(&conn, &user.id, &user.name, true, result.as_ref().err())
                    .await;
                match result {
                    Ok(()) => {
                        tracing::info!(container = %user.name, "container paused for the copy");
                        exec.journal.log(
                            self.now(),
                            "info",
                            format!("Contenedor {} en pausa durante la copia", user.name),
                        );
                        if let Some(last) = exec.paused.last_mut() {
                            last.confirmed = true;
                        }
                    }
                    Err(e) => {
                        // A definite refusal did not pause it; a timeout or a cut may have.
                        if !e.is_transient() {
                            exec.paused.pop();
                        }
                        return Err(Failure::Run(RunError::transient(
                            code("ContainerPauseFailed"),
                            format!("No se pudo pausar {}: {}", user.name, e.message),
                        )));
                    }
                }
            }
        }
        Ok(conn.clone().with_access(files))
    }

    /// Resumes every container paused by this attempt (idempotent). Never cancelled: a
    /// container must not stay paused.
    async fn resume_paused(&self, exec: &mut Exec) {
        let paused = std::mem::take(&mut exec.paused);
        if paused.is_empty() {
            return;
        }
        let Ok(volumes) = self.d.connectors.docker_volumes() else {
            return;
        };
        for PausedContainer {
            conn,
            id,
            name,
            confirmed,
        } in paused
        {
            let mut result = volumes.set_paused(&conn, &id, false).await;
            if confirmed
                && let Err(e) = &result
                && e.is_transient()
            {
                // One more try after a network blip.
                self.d.sleeper.sleep(Duration::from_secs(2)).await;
                result = volumes.set_paused(&conn, &id, false).await;
            }
            if !confirmed {
                // The pause never confirmed: resuming is only a precaution.
                match result {
                    Ok(()) => {
                        self.audit_pause(&conn, &id, &name, false, None).await;
                        tracing::info!(container = %name, "container resumed after an unconfirmed pause");
                    }
                    Err(e) => {
                        tracing::debug!(container = %name, error = %e, "precautionary resume not needed");
                    }
                }
                continue;
            }
            self.audit_pause(&conn, &id, &name, false, result.as_ref().err())
                .await;
            match result {
                Ok(()) => {
                    tracing::info!(container = %name, "container resumed after the copy");
                    exec.journal.log(
                        self.now(),
                        "info",
                        format!("Contenedor {name} reanudado tras la copia"),
                    );
                }
                Err(e) => {
                    tracing::error!(container = %name, error = %e, "the container could not be resumed");
                    exec.journal.warn(
                        self.now(),
                        "ContainerResumeFailed",
                        None,
                        format!(
                            "No se pudo reanudar {name}: {}. Reanúdalo a mano (docker unpause {name})",
                            e.message
                        ),
                    );
                    exec.run_warnings = exec.run_warnings.saturating_add(1);
                }
            }
        }
    }

    /// `ContainerActionPerformed` (pause / unpause) in the inventory of the server. Best
    /// effort: the action already happened.
    async fn audit_pause(
        &self,
        conn: &ResolvedAccess,
        id: &str,
        name: &str,
        paused: bool,
        error: Option<&crate::ports::ConnectorError>,
    ) {
        let Some(inventories) = &self.container_audit else {
            return;
        };
        let (Ok(id), Ok(name)) = (
            arka_domain::containers::ContainerId::new(id),
            arka_domain::containers::ContainerName::new(name),
        ) else {
            return;
        };
        let outcome = error.map_or(arka_domain::containers::ActionOutcome::Done, |e| {
            arka_domain::containers::ActionOutcome::failed(&e.message)
        });
        for _ in 0..3 {
            let mut inventory = match inventories.get(conn.server_id).await {
                Ok(Some(inventory)) => inventory,
                Ok(None) => arka_domain::containers::ContainerInventory::new(conn.server_id),
                Err(e) => {
                    tracing::warn!(error = %e, "container audit: inventory not read");
                    return;
                }
            };
            inventory.record_backup_pause(
                id.clone(),
                name.clone(),
                paused,
                outcome.clone(),
                self.now(),
            );
            match inventories.save(&mut inventory).await {
                Ok(()) => return,
                Err(crate::ports::RepoError::Conflict { .. }) => {}
                Err(e) => {
                    tracing::warn!(error = %e, "container audit not stored");
                    return;
                }
            }
        }
    }

    /// Files: every file is streamed straight into the zip (Extracting ⇉ Compressing).
    /// `entries` = (files, directories and links); `listed` = (directories, paths the
    /// listing skipped).
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    async fn pack_files(
        &self,
        exec: &mut Exec,
        conn: &ResolvedAccess,
        source: &dyn crate::ports::FileSource,
        listing: &ListingSpill,
        listed: (u64, u64, u32),
        ignore: IgnoreReport,
        zip_path: &std::path::Path,
        options: ArchiveOptions,
        version: (VersionId, Timestamp),
    ) -> Result<Packed, Failure> {
        let (files_total, directories, skipped) = listed;
        let (version_id, created_at) = version;
        let run_id = exec.run.id();
        tracing::debug!(path = %listing.path.display(), "reading the spilled listing");
        let snapshot = exec.run.plan().clone();
        let Source::Files {
            access,
            root,
            preserve_metadata,
            ..
        } = snapshot.source()
        else {
            return Err(Failure::Internal(AppError::Internal(
                "file work for a database source".into(),
            )));
        };
        self.begin(exec, RunPhase::Extracting).await?;
        self.begin(exec, RunPhase::Compressing).await?;
        let mut writer = self.d.archiver.begin(zip_path, &options).await?;
        let mut index = IndexBuild::create(self, run_id).await?;
        let indexing = index.is_enabled();
        let mut manifest_entries = ManifestEntries::new(
            self.d
                .staging
                .writer(run_id, MANIFEST_ENTRIES_STAGING_NAME)
                .await?,
        );
        let mut listing_reader =
            ListingSpillReader::new(self.d.staging.reader(run_id, LISTING_STAGING_NAME).await?);
        let mut breakdown = BreakdownAccumulator::default();
        let (mut done, mut copied, mut warnings) = (0u64, 0u64, skipped);
        const PREFETCH: usize = 8;
        while let Some(batch) = listing_reader.next_batch(LISTING_BATCH).await? {
            check(exec)?;
            let mut file_batch = Vec::with_capacity(batch.len());
            for entry in batch {
                if indexing {
                    match entry.kind {
                        EntryKind::Directory => {
                            index.add(file_row(&entry, IndexFileStatus::Stored));
                            index.flush_if_full().await?;
                        }
                        EntryKind::Symlink => {
                            let mut row = file_row(&entry, IndexFileStatus::Stored);
                            row.status = IndexFileStatus::Skipped;
                            row.note = Some("Enlace simbólico: no se copia".into());
                            index.add(row);
                            index.flush_if_full().await?;
                        }
                        EntryKind::File => {}
                    }
                }
                if entry.kind == EntryKind::File {
                    file_batch.push(entry);
                }
            }
            let mut prefetched = std::collections::HashMap::new();
            for (i, file) in file_batch.iter().enumerate() {
                check(exec)?;
                if i % PREFETCH == 0 {
                    exec.sink.publish(ProgressUpdate {
                        bytes_done: clamp(done, exec.meter.total),
                        bytes_total: exec.meter.total,
                        items_done: copied,
                        items_total: Some(files_total),
                        current_item: Some(file.relative.clone()),
                        ..ProgressUpdate::phase_start(RunPhase::Extracting)
                    });
                    prefetched = source
                        .prefetch(
                            conn,
                            &file_batch[i..(i + PREFETCH).min(file_batch.len())],
                            &exec.cancel,
                        )
                        .await?;
                }
                let opened = match prefetched.remove(&file.path) {
                    Some(bytes) => Ok(Box::new(futures::io::Cursor::new(bytes))
                        as Box<dyn futures::io::AsyncRead + Unpin + Send>),
                    None => exec
                        .cancel
                        .run_until_cancelled(source.open(conn, &file.path))
                        .await
                        .ok_or(Failure::Cancelled)?,
                };
                let reader = match opened {
                    Ok(reader) => reader,
                    Err(e) if e.is_not_found() => {
                        tracing::warn!(path = %file.path, "file vanished before it was copied");
                        exec.journal.warn(
                            self.now(),
                            "FileVanished",
                            Some(&file.relative),
                            "Desapareció antes de copiarse",
                        );
                        if indexing {
                            index.add(file_row(file, IndexFileStatus::Vanished));
                            index.flush_if_full().await?;
                        }
                        warnings += 1;
                        continue;
                    }
                    Err(e) if e.kind == ConnectorErrorKind::PermissionDenied => {
                        tracing::warn!(path = %file.path, error = %e, "file skipped: it cannot be read");
                        exec.journal.warn(
                            self.now(),
                            "FileUnreadable",
                            Some(&file.relative),
                            format!("No se puede leer: {}", e.message),
                        );
                        if indexing {
                            index.add(file_row(file, IndexFileStatus::Unreadable));
                            index.flush_if_full().await?;
                        }
                        warnings += 1;
                        continue;
                    }
                    Err(e) => return Err(e.into()),
                };
                let name = format!("files/{}", file.relative);
                let meta = EntryMeta {
                    size: Some(file.size),
                    modified: file.modified,
                    unix_mode: if *preserve_metadata { file.mode } else { None },
                };
                let ctx = self.transfer(exec, RunPhase::Extracting, done, Some(files_total));
                let ctx = with_item(ctx, copied, &file.relative);
                match writer.add_entry(&name, meta, reader, &ctx).await {
                    Ok(stats) => {
                        done = done.saturating_add(stats.bytes);
                        copied += 1;
                        breakdown.add(&file.relative, stats.bytes);
                        let changed = stats.bytes != file.size;
                        if changed {
                            tracing::warn!(path = %file.path, listed = file.size, copied = stats.bytes, "file changed during the copy");
                            exec.journal.warn(
                                self.now(),
                                "FileChanged",
                                Some(&file.relative),
                                format!(
                                    "Cambió mientras se copiaba ({} → {} bytes)",
                                    file.size, stats.bytes
                                ),
                            );
                        }
                        if indexing {
                            let row = file_row(
                                file,
                                if changed {
                                    IndexFileStatus::Changed
                                } else {
                                    IndexFileStatus::Stored
                                },
                            );
                            index.add(with_stats(row, &name, &stats));
                            index.flush_if_full().await?;
                        }
                        manifest_entries.add(&name, stats.bytes).await?;
                    }
                    Err(ArchiveError::Source(e)) if e.is_not_found() => {
                        tracing::warn!(path = %file.path, "file vanished during the copy");
                        exec.journal.warn(
                            self.now(),
                            "FileVanished",
                            Some(&file.relative),
                            "Desapareció mientras se copiaba",
                        );
                        if indexing {
                            index.add(file_row(file, IndexFileStatus::Vanished));
                            index.flush_if_full().await?;
                        }
                        warnings += 1;
                    }
                    Err(ArchiveError::Source(e))
                        if e.kind == ConnectorErrorKind::PermissionDenied =>
                    {
                        tracing::warn!(path = %file.path, error = %e, "file skipped: it cannot be read");
                        exec.journal.warn(
                            self.now(),
                            "FileUnreadable",
                            Some(&file.relative),
                            format!("No se puede leer: {}", e.message),
                        );
                        if indexing {
                            index.add(file_row(file, IndexFileStatus::Unreadable));
                            index.flush_if_full().await?;
                        }
                        warnings += 1;
                    }
                    Err(ArchiveError::Source(e)) if e.kind == ConnectorErrorKind::InvalidInput => {
                        tracing::warn!(path = %file.path, error = %e, "file skipped: its name cannot be stored in a zip");
                        exec.journal.warn(
                            self.now(),
                            "NameNotStorable",
                            Some(&file.relative),
                            "Su nombre no cabe en un zip",
                        );
                        if indexing {
                            let mut row = file_row(file, IndexFileStatus::Skipped);
                            row.note = Some("Su nombre no se puede guardar en un zip".into());
                            index.add(row);
                            index.flush_if_full().await?;
                        }
                        warnings += 1;
                    }
                    Err(e) => return Err(e.into()),
                }
                exec.sink.publish(ProgressUpdate {
                    phase: RunPhase::Extracting,
                    bytes_done: clamp(done, exec.meter.total),
                    bytes_total: exec.meter.total,
                    items_done: copied,
                    items_total: Some(files_total),
                    current_item: Some(file.relative.clone()),
                    ..ProgressUpdate::phase_start(RunPhase::Extracting)
                });
            }
        }
        check(exec)?;
        exec.meter.base = done;
        self.complete(exec, RunPhase::Extracting, ByteSize::new(done), copied)
            .await?;
        exec.sink.publish(self.update(exec, RunPhase::Compressing));
        let manifest = Manifest {
            run_id,
            plan: &snapshot,
            created_at,
            source: ManifestSource::Files {
                access: access.as_str(),
                root: root.as_str(),
                files: copied,
                directories,
                warnings,
            },
            options,
            entries: &[],
        };
        let manifest_rows = manifest_entries.finish().await?;
        let entries_reader = self
            .d
            .staging
            .reader(run_id, MANIFEST_ENTRIES_STAGING_NAME)
            .await?;
        let head = manifest.head_json(done);
        let tail = Manifest::tail_json(manifest_rows == 0);
        let manifest_reader = futures::io::Cursor::new(head.into_bytes())
            .chain(entries_reader)
            .chain(futures::io::Cursor::new(tail.as_bytes().to_vec()));
        writer
            .add_entry(
                "manifest.json",
                EntryMeta::default(),
                Box::new(manifest_reader),
                &self.transfer(exec, RunPhase::Compressing, done, None),
            )
            .await?;
        let content = IndexContent {
            tables: Vec::new(),
            objects: Vec::new(),
            server_version: None,
            original: done,
            content_sha256: None,
            ignore: Some(ignore),
        };
        index
            .finish(self, exec, &mut *writer, version_id, created_at, content)
            .await?;
        let summary = writer.finish().await?;
        self.complete(
            exec,
            RunPhase::Compressing,
            summary.stored_size,
            summary.entries,
        )
        .await?;
        Ok(Packed {
            original: ByteSize::new(done),
            uncompressed_entries: summary.original_size,
            stored: summary.stored_size,
            contents: ContentsSummary::Files {
                files: copied,
                directories,
                breakdown: breakdown.finish(),
            },
            warnings,
        })
    }

    /// The ignore files of the listing in the log of the version, and their problems as
    /// warnings (SDD §6.3.2).
    fn journal_ignore(&self, exec: &mut Exec, ignore: &IgnoreReport) {
        let now = self.now();
        for warning in &ignore.warnings {
            tracing::warn!(file = %warning.file, line = ?warning.line, code = warning.code, "ignore file problem");
            exec.journal.warn(
                now,
                warning.code,
                Some(&warning.file),
                warning.message.clone(),
            );
        }
        if ignore.files.is_empty() {
            return;
        }
        tracing::info!(
            files = ignore.files.len(),
            ignored_files = ignore.ignored_files,
            ignored_dirs = ignore.ignored_dirs,
            ignored_bytes = ignore.ignored_bytes,
            "ignore files applied"
        );
        let names: Vec<&str> = ignore.files.iter().map(|f| f.path.as_str()).collect();
        exec.journal.log(
            now,
            "info",
            format!(
                "Ficheros de exclusión aplicados ({}): {}. Excluidos: {} ficheros ({}) y {} carpetas",
                names.len(),
                names.join(", "),
                ignore.ignored_files,
                crate::format::bytes(ByteSize::new(ignore.ignored_bytes)),
                ignore.ignored_dirs
            ),
        );
    }

    /// Delivers the index next to the version, before the version itself. A failure is only
    /// logged: the sidecar is regenerated from the copy inside the zip when it is needed.
    async fn store_index(&self, exec: &mut Exec, target: &RepositoryPath) {
        let Some(path) = exec.scratch.index.take() else {
            return;
        };
        match self
            .d
            .destination
            .store_index(&path, target, Delivery::Move)
            .await
        {
            Ok(()) => tracing::info!(version = %target, "version index delivered"),
            Err(e) => {
                tracing::warn!(version = %target, error = %e, "version index not delivered (it stays inside the zip)");
            }
        }
    }

    /// Preparing with destinations: the primary must be reachable (SDD §10.2); its free
    /// space is the one that counts.
    async fn prepare_primary(
        &self,
        exec: &mut Exec,
        storage: &StorageDeps,
        needed: ByteSize,
    ) -> Result<ByteSize, Failure> {
        let unavailable = |name: &str, why: String| {
            Failure::Run(RunError::permanent(
                code("DestinationUnavailable"),
                format!("El destino principal {name} no está disponible: {why}"),
            ))
        };
        let target = exec.run.plan().targets().primary().destination();
        let Some(primary) = storage
            .ctx
            .destinations
            .get(target)
            .await?
            .filter(|d| !d.is_removed())
        else {
            return Err(unavailable("de la tarea", "ya no existe".into()));
        };
        let name = primary.name().as_str().to_owned();
        let store = storage
            .ctx
            .stores
            .store(&primary)
            .await
            .map_err(|e| unavailable(&name, e.to_string()))?;
        match store.status().await {
            Ok(s) if s.mounted => {}
            Ok(_) => return Err(unavailable(&name, "disco no conectado".into())),
            Err(e) => return Err(unavailable(&name, e.to_string())),
        }
        let free = store
            .free_space()
            .await
            .map_err(|e| unavailable(&name, e.to_string()))?;
        // The maximum space of the primary (SDD §6.11.3): a version that does not fit (with
        // `FreeOldest`, not even freeing everything the safeguards allow) fails here, not
        // half-way.
        if primary.quota().is_some() {
            let versions = self
                .d
                .versions
                .list_by_plan(exec.run.plan().plan_id())
                .await?;
            let incoming = next_version_estimate(&versions, needed);
            if let Some(fit) = quota_fit(&storage.ctx, &primary, incoming).await?
                && !fit.fits()
            {
                observe_quota(&storage.ctx, primary.id(), None, true).await;
                return Err(Failure::Run(RunError::permanent(
                    code("QuotaReached"),
                    quota_reached_message(&primary),
                )));
            }
        }
        exec.primary = Some((primary, store));
        Ok(free)
    }

    /// Storing with destinations: the primary first (its failure fails the attempt), then
    /// every copy (an absent destination leaves the copy pending; a failure never fails the
    /// run). Returns the primary, what was stored there and the outcome of each copy.
    async fn store_all(
        &self,
        exec: &mut Exec,
        storage: &StorageDeps,
        zip: &std::path::Path,
        target: &RepositoryPath,
        sha256: &Sha256,
    ) -> Result<
        (
            Option<DestinationId>,
            (ByteSize, Sha256),
            Option<arka_domain::storage::KeyId>,
            Vec<CopyOutcome>,
        ),
        Failure,
    > {
        let Some((primary, store)) = exec.primary.clone() else {
            return Err(Failure::Internal(AppError::Internal(
                "Storing without a prepared primary".into(),
            )));
        };
        let copies: Vec<_> = exec.run.plan().targets().copies().copied().collect();
        let index = exec.scratch.index.take();
        let total = u64::try_from(copies.len() + 1).unwrap_or(u64::MAX);
        // The index first, next to the version, in every destination that receives it.
        if let Some(index) = &index {
            deliver_index(&*storage.ctx.encryptor, &primary, &*store, index, target).await;
        }
        let ctx = self.transfer(exec, RunPhase::Storing, 0, Some(total));
        let delivery = if copies.is_empty() {
            Delivery::Move
        } else {
            Delivery::Copy
        };
        let stored = deliver(
            &*storage.ctx.encryptor,
            &primary,
            &*store,
            zip,
            target,
            sha256,
            delivery,
            &ctx,
        )
        .await?;
        exec.scratch
            .committed
            .push((store.clone(), stored.path.clone()));
        storage.ctx.observer.delivered(primary.id());
        record_speed(
            &*storage.ctx.outbox,
            primary.id(),
            SpeedDirection::Write,
            SpeedOrigin::Storing,
            stored.size,
            stored.elapsed_ms,
            None,
            ctx.trace().was_throttled(),
            self.now(),
        )
        .await;
        let mut outcomes = Vec::with_capacity(copies.len());
        let mut delivered_bytes = stored.size.bytes();
        for (i, copy) in copies.iter().enumerate() {
            let id = copy.destination();
            // The primary is already stored: an error of the registry of Arka only leaves
            // this copy pending for the synchronizer, it never fails the run (AGENTS.md §9).
            let destination = match storage.ctx.destinations.get(id).await {
                Ok(Some(d)) if !d.is_removed() => d,
                Ok(_) => {
                    tracing::warn!(destination = %id, "copy skipped: the destination no longer exists");
                    continue;
                }
                Err(e) => {
                    tracing::warn!(destination = %id, error = %e, "Copia pendiente: no se pudo leer el destino en la base de datos de Arka");
                    outcomes.push(CopyOutcome::Pending(id));
                    continue;
                }
            };
            if !destination.is_enabled() {
                outcomes.push(CopyOutcome::Pending(id));
                continue;
            }
            let store = match storage.ctx.stores.store(&destination).await {
                Ok(store) => store,
                Err(e) if e.is_transient() => {
                    outcomes.push(CopyOutcome::Pending(id));
                    continue;
                }
                Err(e) => {
                    outcomes.push(CopyOutcome::Failed(
                        id,
                        e.code().to_owned(),
                        copy_failure_message(&destination, &e),
                    ));
                    continue;
                }
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                tracing::info!(destination = %id, "copy pending: destination not connected");
                outcomes.push(CopyOutcome::Pending(id));
                continue;
            }
            // `StopAndWarn`: a copy that does not fit in the maximum space fails (SDD §6.11.3).
            let stop_and_warn = destination
                .quota()
                .is_some_and(|q| q.when_full() == arka_domain::storage::QuotaPolicy::StopAndWarn);
            let fit = if stop_and_warn {
                match quota_fit(&storage.ctx, &destination, stored.size).await {
                    Ok(fit) => fit,
                    Err(e) => {
                        tracing::warn!(destination = %id, error = %e, "Copia pendiente: no se pudo calcular el espacio máximo del destino");
                        outcomes.push(CopyOutcome::Pending(id));
                        continue;
                    }
                }
            } else {
                None
            };
            if let Some(fit) = fit
                && !fit.fits()
            {
                observe_quota(&storage.ctx, id, None, true).await;
                outcomes.push(CopyOutcome::Failed(
                    id,
                    crate::storage::sync::QUOTA_REACHED.to_owned(),
                    quota_reached_message(&destination),
                ));
                continue;
            }
            if let Some(index) = &index {
                deliver_index(
                    &*storage.ctx.encryptor,
                    &destination,
                    &*store,
                    index,
                    target,
                )
                .await;
            }
            let ctx = self.transfer_at(
                exec,
                RunPhase::Storing,
                delivered_bytes,
                Some(total),
                u64::try_from(i).unwrap_or(0),
            );
            match deliver(
                &*storage.ctx.encryptor,
                &destination,
                &*store,
                zip,
                target,
                sha256,
                Delivery::Copy,
                &ctx,
            )
            .await
            {
                Ok(stored) => {
                    delivered_bytes = delivered_bytes.saturating_add(stored.size.bytes());
                    exec.scratch
                        .committed
                        .push((store.clone(), stored.path.clone()));
                    storage.ctx.observer.delivered(id);
                    record_speed(
                        &*storage.ctx.outbox,
                        id,
                        SpeedDirection::Write,
                        SpeedOrigin::Storing,
                        stored.size,
                        stored.elapsed_ms,
                        None,
                        ctx.trace().was_throttled(),
                        self.now(),
                    )
                    .await;
                    outcomes.push(CopyOutcome::Stored(id, stored));
                }
                Err(e) if e.is_transient() => {
                    tracing::warn!(destination = %id, error = %e, "copy pending after an error");
                    exec.journal.warn(
                        self.now(),
                        "CopyPending",
                        None,
                        format!("Copia pendiente en {}: {e}", destination.name()),
                    );
                    outcomes.push(CopyOutcome::Pending(id));
                }
                Err(e) => {
                    tracing::warn!(destination = %id, error = %e, "copy failed");
                    outcomes.push(CopyOutcome::Failed(
                        id,
                        e.code().to_owned(),
                        copy_failure_message(&destination, &e),
                    ));
                }
            }
        }
        let key = stored.key.clone();
        Ok((Some(primary.id()), stored.stored(), key, outcomes))
    }

    /// Retention of every connected destination of the plan (SDD §7.4); the disconnected
    /// ones wait for the synchronizer.
    async fn retention_per_destination(
        &self,
        exec: &mut Exec,
        storage: &StorageDeps,
        created: &BackupVersion,
    ) -> (u32, ByteSize) {
        let snapshot = exec.run.plan().clone();
        let plan = PlanRef {
            id: snapshot.plan_id(),
            targets: snapshot.targets(),
            retention: snapshot.retention(),
        };
        let (mut deleted, mut freed) = (0u32, ByteSize::ZERO);
        for target in snapshot.targets().iter() {
            let id = target.destination();
            let Ok(Some(destination)) = storage.ctx.destinations.get(id).await else {
                continue;
            };
            let Ok(store) = storage.ctx.stores.store(&destination).await else {
                continue;
            };
            if !store.status().await.is_ok_and(|s| s.mounted) {
                continue;
            }
            // A transfer from or to it is running: its retention waits (SDD §6.11.2).
            if retention_paused(&storage.ctx, id).await {
                continue;
            }
            match apply_retention(
                &storage.ctx,
                &*self.d.versions,
                plan,
                id,
                &*store,
                Some(created.id()),
            )
            .await
            {
                Ok(outcome) => {
                    deleted += outcome.deleted;
                    freed = freed + outcome.freed;
                    if outcome.quota_exceeded
                        && target.is_primary()
                        && let Some(limit) =
                            target.retention_or(snapshot.retention()).max_total_size()
                    {
                        let event = DomainEvent::RetentionQuotaExceeded {
                            plan_id: snapshot.plan_id(),
                            server_id: snapshot.server_id(),
                            kept_size: outcome.kept,
                            limit,
                            occurred_at: self.now(),
                        };
                        if let Err(e) = self.d.outbox.append(vec![event]).await {
                            tracing::error!(error = %e, "RetentionQuotaExceeded not stored");
                        }
                    }
                }
                Err(e) => tracing::warn!(destination = %id, error = %e, "retention skipped"),
            }
            // The maximum space of the destination, after the retention of the plan.
            match enforce_quota(&storage.ctx, id, &*store).await {
                Ok(outcome) => {
                    deleted += outcome.deleted;
                    freed = freed + outcome.freed;
                }
                Err(e) => tracing::warn!(destination = %id, error = %e, "quota skipped"),
            }
            exec.sink.publish(ProgressUpdate {
                items_done: u64::from(deleted),
                bytes_done: exec.meter.total.unwrap_or(exec.meter.base),
                bytes_total: exec.meter.total,
                ..ProgressUpdate::phase_start(RunPhase::Retention)
            });
        }
        (deleted, freed)
    }

    fn hook_vars(exec: &Exec, outcome: Option<HookOutcome>) -> HookVariables {
        let snapshot = exec.run.plan();
        HookVariables {
            plan: snapshot.plan_name().as_str().to_owned(),
            server: snapshot.server_name().as_str().to_owned(),
            run_id: exec.run.id().to_string(),
            outcome,
        }
    }

    /// The script before the copy. A failure with `AbortRun` fails the run (permanently:
    /// retrying would run the script again and again); with `WarnAndContinue` it is a
    /// warning of the version.
    async fn before_hook(&self, exec: &mut Exec) -> Result<(), Failure> {
        let Some(hook) = exec.run.plan().options().hooks().before.clone() else {
            return Ok(());
        };
        exec.hook_before_ran = true;
        exec.sink
            .publish(ProgressUpdate::preparing(PreparingStepDto::RunningHook));
        let Some(runner) = &self.hooks else {
            return Err(Failure::Run(RunError::permanent(
                code("HookUnavailable"),
                "Esta instalación no puede ejecutar scripts antes de la copia",
            )));
        };
        tracing::info!("Script previo: {}", hook.display());
        let vars = Self::hook_vars(exec, None);
        let run = runner
            .run(
                exec.run.plan().server_id(),
                &hook,
                &vars,
                exec.cancel.child_token(),
            )
            .await;
        log_hook("previo", &run);
        if run.succeeded() {
            return Ok(());
        }
        if exec.cancel.is_cancelled() {
            return Err(Failure::Cancelled);
        }
        let message = format!("El script previo falló: {}", hook_summary_es(&run));
        match hook.on_failure() {
            HookFailurePolicy::AbortRun => Err(Failure::Run(RunError::permanent(
                code("HookFailed"),
                message,
            ))),
            HookFailurePolicy::WarnAndContinue => {
                tracing::warn!("{message}");
                let now = self.now();
                exec.journal.warn(now, "HookFailed", None, message);
                exec.run_warnings += 1;
                Ok(())
            }
        }
    }

    /// The script after the copy, with a fresh token: it runs even if the copy was
    /// cancelled. Its failure is only a warning of the log: the copy is already made (or
    /// already failed).
    async fn after_hook(&self, exec: &mut Exec, outcome: HookOutcome) {
        let Some(hook) = exec.run.plan().options().hooks().after.clone() else {
            return;
        };
        let Some(runner) = &self.hooks else {
            tracing::warn!("El script posterior no se ejecutó: no hay quien lo ejecute");
            return;
        };
        tracing::info!(
            "Script posterior ({}): {}",
            outcome.as_str(),
            hook.display()
        );
        let vars = Self::hook_vars(exec, Some(outcome));
        let run = runner
            .run(
                exec.run.plan().server_id(),
                &hook,
                &vars,
                CancellationToken::new(),
            )
            .await;
        log_hook("posterior", &run);
        if !run.succeeded() {
            tracing::warn!("El script posterior falló: {}", hook_summary_es(&run));
        }
    }

    /// Retention, then Cleanup, then `Succeeded`.
    async fn finish_success(
        &self,
        exec: &mut Exec,
        version: &BackupVersion,
    ) -> Result<RunOutcome, AppError> {
        // The version is delivered and cataloged: nothing that fails from here (the
        // retention, the cleanup, closing the run) may turn it into a failed run.
        let retention = self.retention_phase(exec, version).await;
        if let Err(e) = self.cleanup_phase(exec).await {
            tracing::warn!(version_id = %version.id(), error = %e, "Cleanup after a cataloged version failed");
        }
        let deleted = match retention {
            Ok(deleted) => deleted,
            Err(e) => {
                tracing::warn!(version_id = %version.id(), error = %e, "retention after a cataloged version failed");
                0
            }
        };
        let now = self.now();
        exec.run.settle_phases(now);
        exec.run.succeed(version.id(), now)?;
        // A run left active would make every later one of its plan `Skipped`: insist.
        let closed = exec.run.clone();
        for wait in [1, 5, 15, 0] {
            // Saving takes the events out of the run: each try needs them.
            exec.run = closed.clone();
            match self.save(exec).await {
                Ok(()) => break,
                Err(e) if wait == 0 => {
                    tracing::error!(version_id = %version.id(), error = %e, "the run could not be saved as succeeded; its version is registered and the next start closes it");
                }
                Err(e) => {
                    tracing::warn!(version_id = %version.id(), error = %e, "the run could not be saved as succeeded: trying again");
                    self.d.sleeper.sleep(Duration::from_secs(wait)).await;
                }
            }
        }
        Ok(RunOutcome::Succeeded {
            version: version.id(),
            warnings: version.warnings(),
            deleted,
        })
    }

    /// Applies the retention policy of the snapshot. Never deletes the new version; a version
    /// that cannot be deleted is skipped (and retried by the next run).
    async fn retention_phase(
        &self,
        exec: &mut Exec,
        created: &BackupVersion,
    ) -> Result<u32, AppError> {
        self.begin(exec, RunPhase::Retention)
            .await
            .map_err(into_app)?;
        let policy = *exec.run.plan().retention();
        let (plan_id, server_id) = (exec.run.plan().plan_id(), exec.run.plan().server_id());
        let (mut deleted, mut freed) = (0u32, ByteSize::ZERO);
        if let Some(storage) = &self.storage {
            let (d, f) = self.retention_per_destination(exec, storage, created).await;
            deleted = d;
            freed = f;
        } else if policy.may_delete() {
            match self.d.versions.list_by_plan(plan_id).await {
                Err(e) => tracing::error!(error = %e, "retention skipped: cannot read versions"),
                Ok(versions) => {
                    let now = self.now();
                    let decision =
                        self.d
                            .calendar
                            .retention(&policy, &versions, now, Some(created.id()));
                    let planned = u64::try_from(decision.delete.len()).unwrap_or(u64::MAX);
                    for (id, reason) in &decision.delete {
                        if *id == created.id() {
                            continue;
                        }
                        // The registry first, re-reading on a concurrent change: the
                        // listing may be stale (e.g. `PinVersion` landed after it) and a
                        // version pinned meanwhile is never deleted (SDD §6.5). Then the file.
                        let marked = crate::catalog_update::update_version(
                            &*self.d.versions,
                            *id,
                            |version| match version.delete(*reason, now) {
                                Ok(()) => Ok(Some(())),
                                Err(e) => {
                                    tracing::warn!(version_id = %id, error = %e, "retention cannot delete");
                                    Ok(None)
                                }
                            },
                        )
                        .await;
                        let version = match marked {
                            Ok(Some((version, ()))) => version,
                            Ok(None) => continue,
                            Err(e) => {
                                tracing::error!(version_id = %id, error = %e, "retention: not recorded");
                                continue;
                            }
                        };
                        match self.d.destination.delete(version.file()).await {
                            Ok(()) | Err(StoreError::NotFound(_)) => {}
                            Err(e) => {
                                tracing::warn!(version_id = %id, error = %e, "retention: file of a deleted version not deleted");
                            }
                        }
                        deleted += 1;
                        freed = freed + version.stored_size();
                        exec.sink.publish(ProgressUpdate {
                            items_done: u64::from(deleted),
                            items_total: Some(planned),
                            bytes_done: exec.meter.total.unwrap_or(exec.meter.base),
                            bytes_total: exec.meter.total,
                            ..ProgressUpdate::phase_start(RunPhase::Retention)
                        });
                    }
                    if decision.quota_exceeded
                        && let Some(limit) = policy.max_total_size()
                    {
                        let event = DomainEvent::RetentionQuotaExceeded {
                            plan_id,
                            server_id,
                            kept_size: decision.kept_size,
                            limit,
                            occurred_at: now,
                        };
                        if let Err(e) = self.d.outbox.append(vec![event]).await {
                            tracing::error!(error = %e, "RetentionQuotaExceeded not stored");
                        }
                    }
                }
            }
        }
        self.complete(exec, RunPhase::Retention, freed, u64::from(deleted))
            .await
            .map_err(into_app)?;
        Ok(deleted)
    }

    /// `Running → Cancelling → Cleanup → Cancelled`.
    async fn finish_cancelled(&self, exec: &mut Exec) -> Result<RunOutcome, AppError> {
        tracing::info!(run_id = %exec.run.id(), "run cancelled");
        exec.run.cancel(self.now())?;
        self.save(exec).await?;
        self.cleanup_phase(exec).await?;
        exec.run.cleanup_done(self.now())?;
        self.save(exec).await?;
        Ok(RunOutcome::Cancelled)
    }

    /// A local file source is read from a snapshot of its volume when the system offers
    /// one; when it cannot be taken, locked files are warnings (SDD §11.7, §10.3).
    async fn snapshot_source(&self, exec: &mut Exec, source: &Source) {
        let (Some(snapshots), Source::Files { access, root, .. }) = (&self.snapshots, source)
        else {
            return;
        };
        if *access != arka_domain::inventory::AccessKind::Local || exec.snapshot.is_some() {
            return;
        }
        // A removable source is snapshotted where its volume is mounted now.
        let root = exec.source_root.clone().unwrap_or_else(|| root.clone());
        match snapshots.snapshot(&root).await {
            SnapshotOutcome::NotNeeded => {}
            SnapshotOutcome::Taken(guard) => {
                tracing::info!(
                    "Instantánea del volumen creada: los ficheros abiertos se copian igualmente"
                );
                exec.snapshot = Some(guard);
            }
            SnapshotOutcome::Unavailable(reason) => {
                let message = format!(
                    "Sin instantánea del volumen ({reason}): los ficheros bloqueados se avisarán"
                );
                tracing::warn!("{message}");
                let now = self.now();
                // Only in the log: the locked files are the warnings of the version (SDD §11.7).
                exec.journal.warn(now, "SnapshotUnavailable", None, message);
            }
        }
    }

    /// The `Cleanup` phase of the current attempt. File removal never fails the run.
    async fn cleanup_phase(&self, exec: &mut Exec) -> Result<(), AppError> {
        // The snapshot of the volume goes first.
        exec.snapshot = None;
        let opened = match exec.run.begin_phase(RunPhase::Cleanup, self.now()) {
            Ok(()) => true,
            Err(e) => {
                // The files are removed anyway (a cleanup that does not run would leak the
                // staging and the uncataloged versions); the failure only costs the phase
                // row.
                tracing::warn!(run_id = %exec.run.id(), error = %e, "Cleanup phase not opened; files are removed anyway");
                false
            }
        };
        if opened {
            if let Err(e) = self.save(exec).await {
                tracing::warn!(run_id = %exec.run.id(), error = %e, "Cleanup phase not saved; files are removed anyway");
            }
            exec.sink.publish(self.update(exec, RunPhase::Cleanup));
        }
        let removed = self.cleanup_files(exec).await;
        if opened {
            exec.run
                .complete_phase(RunPhase::Cleanup, ByteSize::ZERO, removed, self.now())?;
            self.save(exec).await?;
        }
        Ok(())
    }

    /// Deletes an uncataloged delivered file, the leftovers of interrupted deliveries in the
    /// plan folder and the staging folder. Returns how many things were removed.
    async fn cleanup_files(&self, exec: &mut Exec) -> u64 {
        let mut removed = 0;
        // An unfinished deduplicated write: its packs without a segment and its locks.
        if let Some(dedup) = exec.scratch.dedup.take() {
            removed += u64::from(dedup.cleanup().await);
        }
        for (store, path) in std::mem::take(&mut exec.scratch.committed) {
            match store.delete(&path).await {
                Ok(()) => removed += 1,
                Err(e) => tracing::warn!(error = %e, "uncataloged file not removed"),
            }
        }
        let primary = exec
            .primary
            .as_ref()
            .map_or_else(|| self.d.destination.clone(), |(_, store)| store.clone());
        match primary.remove_orphans(exec.run.plan().repo_subdir()).await {
            Ok(n) => removed += u64::from(n),
            Err(e) => tracing::warn!(error = %e, "orphan files not removed"),
        }
        if let Err(e) = self.d.staging.cleanup(exec.run.id()).await {
            tracing::warn!(error = %e, "staging not removed");
        }
        removed
    }

    /// After an internal error: delete files and try to leave the run in a terminal state.
    async fn abort_internal(&self, exec: &mut Exec, error: &AppError) {
        self.cleanup_files(exec).await;
        let now = self.now();
        let closed = match exec.run.state() {
            RunState::Running => exec.run.fail(
                RunError::permanent(code("Internal"), format!("Error interno: {error}")),
                now,
            ),
            RunState::Retrying => exec.run.exhaust_retries(now),
            RunState::Cancelling => exec.run.cleanup_done(now),
            _ => return,
        };
        if closed.is_ok()
            && let Err(e) = self.d.runs.save(&mut exec.run).await
        {
            tracing::error!(error = %e, "could not record the failed run");
        }
    }

    /// Waits for the back-off; `true` if the run was cancelled meanwhile.
    async fn wait_or_cancel(&self, delay: Duration, cancel: &CancellationToken) -> bool {
        if cancel.is_cancelled() {
            return true;
        }
        let sleep = self.d.sleeper.sleep(delay);
        let cancelled = cancel.cancelled();
        pin_mut!(cancelled);
        match select(sleep, cancelled).await {
            Either::Left(_) => cancel.is_cancelled(),
            Either::Right(_) => true,
        }
    }

    // --- Small helpers ---------------------------------------------------------------------

    async fn save(&self, exec: &mut Exec) -> Result<(), AppError> {
        self.d.runs.save(&mut exec.run).await.map_err(Into::into)
    }

    fn update(&self, exec: &Exec, phase: RunPhase) -> ProgressUpdate {
        ProgressUpdate {
            bytes_done: clamp(exec.meter.base, exec.meter.total),
            bytes_total: exec.meter.total,
            ..ProgressUpdate::phase_start(phase)
        }
    }

    async fn begin(&self, exec: &mut Exec, phase: RunPhase) -> Result<(), Failure> {
        tracing::info!(
            attempt = exec.run.attempt(),
            "{}: inicio",
            phase_label(phase)
        );
        exec.run.begin_phase(phase, self.now())?;
        self.save(exec).await?;
        exec.journal.log(
            self.now(),
            "info",
            format!(
                "{}: inicio (intento {})",
                phase_label(phase),
                exec.run.attempt()
            ),
        );
        exec.sink.publish(self.update(exec, phase));
        Ok(())
    }

    async fn complete(
        &self,
        exec: &mut Exec,
        phase: RunPhase,
        bytes: ByteSize,
        items: u64,
    ) -> Result<(), Failure> {
        let finished = self.now();
        exec.run.complete_phase(phase, bytes, items, finished)?;
        self.save(exec).await?;
        exec.journal.log(
            self.now(),
            "info",
            format!(
                "{}: completada · {} · {} elementos",
                phase_label(phase),
                crate::format::bytes(bytes),
                crate::format::integer(items)
            ),
        );
        tracing::info!(
            attempt = exec.run.attempt(),
            bytes = bytes.bytes(),
            items,
            elapsed_ms = exec
                .run
                .phases()
                .iter()
                .rev()
                .find(|p| p.phase() == phase)
                .map(|p| (finished - p.started_at()).as_millis()),
            "{}: completada · {} · {} elementos",
            phase_label(phase),
            crate::format::bytes(bytes),
            crate::format::integer(items)
        );
        Ok(())
    }

    /// Context for a connector / archiver call: bytes are offset by the meter (pipeline-wide
    /// progress) plus `bytes_offset` within the phase.
    fn transfer(
        &self,
        exec: &Exec,
        phase: RunPhase,
        bytes_offset: u64,
        items_total: Option<u64>,
    ) -> TransferContext {
        self.transfer_at(exec, phase, bytes_offset, items_total, 0)
    }

    /// [`Self::transfer`] whose `items_done` starts at `items_done_base`: a loop over N
    /// destinations keeps `items_total = N` and advances `items_done` 0..N.
    fn transfer_at(
        &self,
        exec: &Exec,
        phase: RunPhase,
        bytes_offset: u64,
        items_total: Option<u64>,
        items_done_base: u64,
    ) -> TransferContext {
        let sink = exec.sink.clone();
        let base = exec.meter.base.saturating_add(bytes_offset);
        let total = exec.meter.total;
        let trace = Arc::new(crate::ports::BandwidthTrace::default());
        let limit = trace.clone();
        TransferContext::new(exec.cancel.clone(), move |t: Transfer| {
            sink.publish(ProgressUpdate {
                phase,
                bytes_done: clamp(base.saturating_add(t.bytes), total),
                bytes_total: total,
                items_done: items_done_base.saturating_add(t.items),
                items_total,
                current_item: t.current_item,
                ..ProgressUpdate::phase_start(phase)
            });
            sink.limit(limit.limit_bps());
        })
        .with_trace(trace)
    }
}

/// The index of a dump: the `.sql` row (added while the zip closes), its tables (and views)
/// and its objects.
struct DbIndexContent {
    row: IndexFile,
    content: IndexContent,
}

/// The index rows of a dump: the `.sql` itself, its tables (and views) and its objects.
fn db_index_content(
    database: &str,
    entry: &str,
    entry_stats: &EntryStats,
    stats: &DumpStats,
) -> DbIndexContent {
    let sql = with_stats(
        IndexFile {
            size: stats.bytes,
            mode: Some(0o644),
            ..IndexFile::new(
                entry.strip_prefix("db/").unwrap_or(entry),
                IndexFileKind::File,
                IndexFileStatus::Stored,
            )
        },
        entry,
        entry_stats,
    );
    let mut tables: Vec<IndexTable> = stats
        .per_table
        .iter()
        .map(|t| IndexTable {
            schema: t
                .detail
                .schema
                .clone()
                .or_else(|| Some(database.to_owned())),
            name: t.name.clone(),
            kind: "table".to_owned(),
            engine: t.detail.engine.clone(),
            collation: t.detail.collation.clone(),
            rows: Some(t.rows),
            data_bytes: t.detail.data_bytes,
            index_bytes: t.detail.index_bytes,
            dump_bytes: Some(t.bytes),
            dump_sha256: t.detail.sha256.clone(),
            create_sql: t.detail.create_sql.clone(),
        })
        .collect();
    tables.extend(
        stats
            .objects
            .iter()
            .filter(|o| o.kind == "view")
            .map(|v| IndexTable {
                schema: Some(database.to_owned()),
                name: v.name.clone(),
                kind: "view".to_owned(),
                dump_sha256: v.definition_sha256.clone(),
                ..IndexTable::default()
            }),
    );
    let content_sha256 = sql.sha256.clone();
    DbIndexContent {
        row: sql,
        content: IndexContent {
            content_sha256,
            ignore: None,
            tables,
            objects: stats
                .objects
                .iter()
                .map(|o| IndexObject {
                    kind: o.kind.clone(),
                    name: o.name.clone(),
                    definition_sha256: o.definition_sha256.clone(),
                    definer: o.definer.clone(),
                })
                .collect(),
            server_version: Some(stats.server_version.clone()).filter(|v| !v.trim().is_empty()),
            original: stats.bytes,
        },
    }
}

/// Sets the item counter and name of a per-file context.
/// The output of a script, line by line, in the run log (never in the activity).
fn log_hook(stage: &str, run: &HookRun) {
    for line in run.output.lines() {
        tracing::info!("[script {stage}] {line}");
    }
    if run.truncated {
        tracing::info!("[script {stage}] … (salida recortada a 64 KB)");
    }
    tracing::info!("Script {stage}: {}", run.summary());
}

/// "salió con el código 2", "superó su tiempo máximo (60 s)"…
fn hook_summary_es(run: &HookRun) -> String {
    if run.timed_out {
        return format!(
            "superó su tiempo máximo ({} s)",
            run.duration.as_secs().max(1)
        );
    }
    if let Some(error) = &run.error {
        return format!("no se pudo ejecutar ({error})");
    }
    match run.exit_code {
        Some(code) => format!("salió con el código {code}"),
        None => "se interrumpió".to_owned(),
    }
}

fn with_item(ctx: TransferContext, index: u64, name: &str) -> TransferContext {
    let inner = ctx.clone();
    let name = name.to_owned();
    ctx.with_progress(move |t: Transfer| {
        inner.report(Transfer {
            bytes: t.bytes,
            items: index,
            current_item: Some(name.clone()),
        });
    })
}

fn clamp(done: u64, total: Option<u64>) -> u64 {
    total.map_or(done, |t| done.min(t))
}

fn check(exec: &Exec) -> Result<(), Failure> {
    if exec.cancel.is_cancelled() {
        Err(Failure::Cancelled)
    } else {
        Ok(())
    }
}

/// An error item in the middle of a listing stream: a path the source could not read
/// (permissions, vanished while listing, a name that is not UTF-8…). The listing goes on and
/// the path becomes a warning of the version; any other error fails the attempt.
fn is_listing_warning(e: &crate::ports::ConnectorError) -> bool {
    matches!(
        e.kind,
        ConnectorErrorKind::PermissionDenied
            | ConnectorErrorKind::NotFound
            | ConnectorErrorKind::InvalidInput
    )
}

fn into_app(f: Failure) -> AppError {
    match f {
        Failure::Internal(e) => e,
        Failure::Cancelled => AppError::Internal("cancelled".into()),
        Failure::Run(e) => AppError::Internal(e.to_string()),
    }
}

#[cfg(test)]
mod listing_progress_tests {
    use std::sync::Arc;

    use arka_domain::shared::{PlanId, RunId, ServerId};

    use super::ListingToProgress;
    use crate::dto::{PreparingStepDto, RunPhaseDto};
    use crate::execution::MemoryProgressRegistry;
    use crate::ports::{ListingObserver, ListingProgress, ProgressRegistry};
    use crate::testing::FixedClock;

    #[test]
    fn a_listing_report_becomes_a_preparing_sample() {
        let registry = MemoryProgressRegistry::new(Arc::new(FixedClock::default()));
        let sink = registry.open(RunId::new(), PlanId::new(), ServerId::new());
        ListingToProgress(sink).listed(&ListingProgress {
            dirs: 12,
            files: 12_340,
            bytes: 1_200_000_000,
            current_dir: "/root/shop/img".into(),
        });
        let sample = registry.snapshot().remove(0);
        assert_eq!(sample.phase, RunPhaseDto::Preparing);
        assert_eq!(sample.step, Some(PreparingStepDto::Listing));
        assert_eq!(sample.items_done, 12_340);
        assert_eq!(sample.found_bytes, Some(1_200_000_000));
        assert_eq!(sample.found_dirs, Some(12));
        assert_eq!(sample.current_item.as_deref(), Some("/root/shop/img"));
        assert_eq!(sample.bytes_done, 0, "the bytes found are not throughput");
        assert_eq!(sample.throughput_bps, 0);
    }
}
