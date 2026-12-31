//! The restore pipeline (SDD §10.7).
//!
//! ```text
//! Queued ─start─▶ per server (in parallel), with its slot: Preparing of each item
//!                 ─▶ SafetyBackup of the job (no slot held: the backups need it)
//!                 ─▶ per server (in parallel), with its slot, item after item (DB first):
//!                    Fetching → Verifying → Restoring → Validating → Cleanup
//!                 ─▶ Succeeded | PartiallySucceeded | Failed | Cancelled
//! ```
//!
//! - **Slots**: an item only touches a server while holding that server's slot of the
//!   executor, shared with the backups, so a restore never runs at the same time as a backup
//!   of the same server. Items of this computer (`LocalFolder`) need no slot.
//! - **Safety backup**: before touching anything the job runs `RunPlanNow` of the plans of the
//!   replaced resources (or joins the backup already running), waits for them and goes on
//!   only if they all succeed; their versions are pinned ("antes de restaurar") and recorded
//!   in the job so the UI can offer "Deshacer". If one fails nothing is touched and every
//!   item fails.
//! - **Verifying** checks the SHA-256 against the registry and the CRC of every entry, and
//!   the entries against *zip slip*, **before** anything is written.
//! - **Failures are per item**: an item that fails runs its `Cleanup` and the others go on
//!   (`PartiallySucceeded`). `Cleanup` always runs: it deletes the staging copy and, if a
//!   `CreateNew` failed, the database Arka created (never one that existed before).
//! - **Cancellation** is checked at every safe point (between phases, statements and
//!   files); the item in progress cleans up and ends `Cancelled`, the pending ones `Skipped`.
//! - The events of the job (`Restore*`) reach the outbox with every save, and every log
//!   line goes to `runs/<restore_id>.log` (span [`RUN_LOG_SPAN`]).

use arka_time::civil::Date;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::catalog::BackupVersion;
use arka_domain::execution::{RunError, RunState};
use arka_domain::inventory::{Access, AccessKind, Host};
use arka_domain::restore::{
    ConflictPolicy, ItemOutcome, ItemState, RestoreJob, RestorePhase, RestoreState, RestoreTarget,
    keep_both_name,
};
use arka_domain::shared::{ByteSize, PlanId, RestoreId, RestoreItemId, RunId, ServerId, VersionId};
use arka_domain::tasks::{Glob, RemotePath, TableFilter};
use arka_time::Timestamp;
use async_trait::async_trait;
use futures::future::{Either, join_all, select};
use futures::io::{AsyncReadExt, AsyncWriteExt};
use futures::lock::Mutex;
use futures::pin_mut;
use tokio_util::sync::CancellationToken;
use tracing::Instrument;

use super::RUN_LOG_SPAN;
use super::failure::{Failure, code};
use super::restore_progress::{RestoreProgress, RestoreSample, RestoreSink};
use crate::bus::CommandBus;
use crate::commands::RunPlanNow;
use crate::error::{AppError, ConflictKind};
use crate::ports::{
    ArchiveEntries, ArchiveEntryKind, ArchiveError, ArchiveReader, Archiver, BackupLauncher, Clock,
    ConnectorErrorKind, DatabaseCreation, DbRestoreStats, DestinationStore, EntryMeta, PowerGuard,
    ResolvedAccess, RestoreRegistry, RestoreRepository, RunExecutor, RunRepository, SecretStore,
    ServerRepository, ServerSlot, ServerSlots, Sleeper, StagingArea, Transfer, TransferContext,
    VersionRepository,
};
use crate::support::resolve_access;

/// How often the safety backups are polled.
pub const SAFETY_POLL: Duration = Duration::from_millis(500);
/// Connection timeout of the target accesses.
pub const RESTORE_CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// The ports the restore pipeline uses.
#[derive(Clone)]
pub struct RestoreDeps {
    pub restores: Arc<dyn RestoreRepository>,
    pub versions: Arc<dyn VersionRepository>,
    pub servers: Arc<dyn ServerRepository>,
    pub runs: Arc<dyn RunRepository>,
    pub secrets: Arc<dyn SecretStore>,
    pub registry: Arc<RestoreRegistry>,
    pub archives: Arc<dyn ArchiveReader>,
    /// Verifies the version (SHA-256 + CRC) before anything is written.
    pub archiver: Arc<dyn Archiver>,
    pub destination: Arc<dyn DestinationStore>,
    pub staging: Arc<dyn StagingArea>,
    pub clock: Arc<dyn Clock>,
    pub sleeper: Arc<dyn Sleeper>,
    pub slots: Arc<dyn ServerSlots>,
    pub launcher: Arc<dyn BackupLauncher>,
    /// To cancel the safety backups of a cancelled restore.
    pub run_executor: Arc<dyn RunExecutor>,
    pub progress: Arc<RestoreProgress>,
    pub power: Arc<dyn PowerGuard>,
    /// Free space where an item writes (SDD §10.9): `Preparing` fails if it does not fit.
    pub space: Option<Arc<dyn crate::space::ports::SpaceGauge>>,
    /// Reads deduplicated versions from their repository (ADR-013 §7); without it they
    /// cannot be restored.
    pub reader: Option<Arc<dyn crate::ports::VersionReader>>,
}

/// The `BackupLauncher` of the app: `RunPlanNow` through the bus.
#[async_trait]
impl BackupLauncher for CommandBus {
    async fn launch(&self, plan: PlanId) -> Result<RunId, AppError> {
        self.dispatch(RunPlanNow::manual(plan)).await
    }
}

fn permanent(c: &str, message: impl Into<String>) -> Failure {
    Failure::Run(RunError::permanent(code(c), message))
}

/// The staging folder of an item (`staging/<item id>`).
fn staging_run(item: RestoreItemId) -> RunId {
    RunId::from_uuid(*item.as_uuid())
}

/// What one item carries through its phases.
struct Work {
    id: RestoreItemId,
    version_id: VersionId,
    target: RestoreTarget,
    sink: Option<Arc<RestoreSink>>,
    version: Option<BackupVersion>,
    conn: Option<ResolvedAccess>,
    /// `Preparing` saw no database with the target name (a `CreateNew`).
    db_absent_before: bool,
    /// The restorer reported that it created the database of a `CreateNew`.
    db_created: bool,
    /// The version file read (in place or copied to the staging area).
    file: Option<PathBuf>,
    staged: bool,
    archive: Option<Box<dyn ArchiveEntries>>,
    db_stats: Option<DbRestoreStats>,
    files: FilesResult,
    warnings: u32,
    finished: bool,
}

#[derive(Debug, Default, Clone, Copy)]
struct FilesResult {
    expected: u64,
    written: u64,
    written_expected_bytes: u64,
    bytes: u64,
    skipped: u64,
    failed: u64,
}

impl Work {
    fn server(&self) -> Option<ServerId> {
        self.target.server()
    }
}

/// The job shared by the items running in parallel; every change is saved at once.
struct Shared<'a> {
    job: Mutex<RestoreJob>,
    restores: &'a dyn RestoreRepository,
    clock: &'a dyn Clock,
    cancel: CancellationToken,
}

impl Shared<'_> {
    async fn update(
        &self,
        f: impl FnOnce(&mut RestoreJob, Timestamp) -> Result<(), DomainError>,
    ) -> Result<(), Failure> {
        let mut job = self.job.lock().await;
        f(&mut job, self.clock.now())?;
        self.restores.save(&mut job).await?;
        Ok(())
    }

    fn check(&self) -> Result<(), Failure> {
        if self.cancel.is_cancelled() {
            Err(Failure::Cancelled)
        } else {
            Ok(())
        }
    }
}

/// Executes queued restore jobs. One instance is shared by the executor.
pub struct RestorePipeline {
    d: RestoreDeps,
}

impl RestorePipeline {
    #[must_use]
    pub const fn new(deps: RestoreDeps) -> Self {
        Self { d: deps }
    }

    fn now(&self) -> Timestamp {
        self.d.clock.now()
    }

    /// Runs a `Queued` job to a terminal state. `Err` only for internal errors (persistence).
    pub async fn execute(
        &self,
        id: RestoreId,
        cancel: CancellationToken,
    ) -> Result<RestoreState, AppError> {
        let mut job = self
            .d
            .restores
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("restore", id))?;
        if job.state() != RestoreState::Queued {
            return Err(DomainError::InvalidTransition {
                from: job.state().as_str(),
                action: "execute",
            }
            .into());
        }
        if cancel.is_cancelled() {
            job.cancel(self.now())?;
            self.d.restores.save(&mut job).await?;
            return Ok(RestoreState::Cancelled);
        }
        let _power = self.d.power.hold("Arka: restauración en curso");
        let span = tracing::info_span!(RUN_LOG_SPAN, run_id = %id);
        let result = self.drive(job, cancel).instrument(span.clone()).await;
        let _entered = span.enter();
        match &result {
            Ok(state) => {
                tracing::info!(restore_id = %id, state = state.as_str(), "restauración terminada")
            }
            Err(e) => {
                tracing::error!(restore_id = %id, error = %e, "restauración interrumpida por un error interno")
            }
        }
        result
    }

    async fn drive(
        &self,
        mut job: RestoreJob,
        cancel: CancellationToken,
    ) -> Result<RestoreState, AppError> {
        job.start(self.now())?;
        self.d.restores.save(&mut job).await?;
        tracing::info!(
            items = job.items().len(),
            copia_previa = job.safety_backup().is_on(),
            "Restauración: inicio"
        );
        let mut works: Vec<Work> = job
            .items()
            .iter()
            .map(|i| Work {
                id: i.id(),
                version_id: i.version(),
                target: i.target().clone(),
                sink: Some(Arc::new(self.d.progress.open(
                    job.id(),
                    i.id(),
                    i.target().server(),
                    i.resource_plan(),
                ))),
                version: None,
                conn: None,
                db_absent_before: false,
                db_created: false,
                file: None,
                staged: false,
                archive: None,
                db_stats: None,
                files: FilesResult::default(),
                warnings: 0,
                finished: false,
            })
            .collect();
        // The database of a server before its files.
        works.sort_by_key(|w| !matches!(w.target, RestoreTarget::Database { .. }));
        let shared = Shared {
            job: Mutex::new(job),
            restores: &*self.d.restores,
            clock: &*self.d.clock,
            cancel: cancel.clone(),
        };

        // 1. Preparing, per server in parallel.
        let groups = self.group(works);
        let groups = join_all(groups.into_iter().map(|g| self.prepare_group(&shared, g))).await;
        let mut works: Vec<Work> = groups.into_iter().flatten().collect();

        // 2. Safety backup of the job (no slot is held: the backups need them).
        self.safety_backup(&shared, &mut works).await;

        // 3. The rest, per server in parallel, item after item.
        let groups = self.group(works);
        let groups = join_all(groups.into_iter().map(|g| self.restore_group(&shared, g))).await;
        let mut works: Vec<Work> = groups.into_iter().flatten().collect();

        // 4. Whatever did not run (a cancellation): prepared items clean up, pending ones are
        // skipped. Then the end of the job.
        for work in works.iter_mut().filter(|w| !w.finished) {
            self.end_with(&shared, work, Failure::Cancelled).await;
        }
        let mut job = shared.job.into_inner();
        let now = self.now();
        // Cancelled before every item finished (a job whose items all ended keeps its result).
        let interrupted = job.items().iter().any(|i| {
            i.is_alive() || matches!(i.state(), ItemState::Cancelled | ItemState::Skipped)
        });
        if cancel.is_cancelled() && interrupted {
            job.cancel(now)?;
        }
        for work in &works {
            if job.item(work.id).is_some_and(|i| i.is_alive()) {
                job.cancel_item(work.id, now)?;
            }
        }
        let state = job.finish(now)?;
        self.d.restores.save(&mut job).await?;
        drop(works);
        Ok(state)
    }

    /// Items by server (this computer last), keeping their order.
    fn group(&self, works: Vec<Work>) -> Vec<Vec<Work>> {
        let mut order: Vec<Option<ServerId>> = Vec::new();
        let mut groups: HashMap<Option<ServerId>, Vec<Work>> = HashMap::new();
        for w in works {
            let key = w.server();
            if !order.contains(&key) {
                order.push(key);
            }
            groups.entry(key).or_default().push(w);
        }
        order
            .into_iter()
            .filter_map(|k| groups.remove(&k))
            .collect()
    }

    /// Waits for the slot of a server (none for this computer), or the cancellation.
    async fn slot(
        &self,
        server: Option<ServerId>,
        cancel: &CancellationToken,
    ) -> Option<Option<ServerSlot>> {
        let Some(server) = server else {
            return Some(None);
        };
        let acquire = self.d.slots.acquire(server);
        let cancelled = cancel.cancelled();
        pin_mut!(acquire, cancelled);
        match select(acquire, cancelled).await {
            Either::Left((slot, _)) => Some(Some(slot)),
            Either::Right(_) => None,
        }
    }

    async fn prepare_group(&self, shared: &Shared<'_>, mut works: Vec<Work>) -> Vec<Work> {
        let server = works.first().and_then(Work::server);
        let Some(_slot) = self.slot(server, &shared.cancel).await else {
            return works;
        };
        for work in &mut works {
            if shared.cancel.is_cancelled() {
                break;
            }
            if let Err(f) = self.prepare(shared, work).await {
                self.end_with(shared, work, f).await;
            }
        }
        works
    }

    async fn restore_group(&self, shared: &Shared<'_>, mut works: Vec<Work>) -> Vec<Work> {
        if works.iter().all(|w| w.finished) {
            return works;
        }
        let server = works.first().and_then(Work::server);
        let Some(_slot) = self.slot(server, &shared.cancel).await else {
            return works;
        };
        for work in works.iter_mut().filter(|w| !w.finished) {
            if shared.cancel.is_cancelled() {
                break;
            }
            match self.restore_item(shared, work).await {
                Ok(outcome) => self.succeed(shared, work, outcome).await,
                Err(f) => self.end_with(shared, work, f).await,
            }
        }
        works
    }

    // --- Phases -------------------------------------------------------------------------

    async fn begin(
        &self,
        shared: &Shared<'_>,
        work: &Work,
        phase: RestorePhase,
    ) -> Result<(), Failure> {
        shared.check()?;
        shared
            .update(|job, now| job.begin_item_phase(work.id, phase, now))
            .await?;
        tracing::info!(item = %work.id, "{}: inicio", phase.label());
        if let Some(sink) = &work.sink {
            sink.publish(RestoreSample::phase_start(phase));
        }
        Ok(())
    }

    async fn complete(
        &self,
        shared: &Shared<'_>,
        work: &Work,
        phase: RestorePhase,
        bytes: u64,
        items: u64,
    ) -> Result<(), Failure> {
        shared
            .update(|job, now| {
                job.complete_item_phase(work.id, phase, ByteSize::new(bytes), items, now)
            })
            .await?;
        tracing::info!(
            item = %work.id,
            "{}: completada · {} · {} elementos",
            phase.label(),
            crate::format::bytes(ByteSize::new(bytes)),
            crate::format::integer(items)
        );
        Ok(())
    }

    /// Progress of a connector call within a phase.
    fn transfer(
        &self,
        cancel: &CancellationToken,
        work: &Work,
        phase: RestorePhase,
        base: u64,
        total: Option<u64>,
        items_total: Option<u64>,
    ) -> TransferContext {
        let sink = work.sink.clone();
        TransferContext::new(cancel.clone(), move |t: Transfer| {
            if let Some(sink) = &sink {
                sink.publish(RestoreSample {
                    phase,
                    bytes_done: base.saturating_add(t.bytes),
                    bytes_total: total,
                    items_done: t.items,
                    items_total,
                    current_item: t.current_item,
                });
            }
        })
    }

    async fn connect(
        &self,
        target: &RestoreTarget,
        version: Option<&BackupVersion>,
    ) -> Result<ResolvedAccess, Failure> {
        let Some(server_id) = target.server() else {
            let host = Host::parse("localhost")?;
            return Ok(ResolvedAccess::new(
                ServerId::new(),
                host,
                Access::local(),
                RESTORE_CONNECT_TIMEOUT,
                Vec::new(),
            ));
        };
        let server =
            self.d.servers.get(server_id).await?.ok_or_else(|| {
                permanent("ServerNotFound", "El servidor de destino ya no existe")
            })?;
        let kind = target.access();
        // The effective access: Docker over the SFTP login is resolved (RF-33).
        let access = server.effective_access(kind).ok_or_else(|| {
            permanent(
                "AccessNotFound",
                format!("El servidor {} ya no tiene acceso {kind}", server.name()),
            )
        })?;
        let conn = resolve_access(
            &*self.d.secrets,
            server_id,
            server.host(),
            &access,
            RESTORE_CONNECT_TIMEOUT,
        )
        .await?;
        // A SQLite target is a file of the server (or of this computer).
        if let RestoreTarget::Database {
            file: Some(file), ..
        } = target
        {
            return Ok(conn.with_sqlite_file(file.clone()));
        }
        // Files into a Docker volume (RF-58) are written by the Docker volume writer with
        // the SSH login of the Docker access: no container to resolve.
        if kind != AccessKind::Docker || matches!(target, RestoreTarget::ServerFiles { .. }) {
            return Ok(conn);
        }
        // A database in a container goes back into the container of its version: the
        // snapshot of the run that produced it names it.
        let run = match version {
            Some(v) => self.d.runs.get(v.run_id()).await?,
            None => None,
        };
        let Some(source) = run.map(|r| r.plan().source().clone()) else {
            return Err(permanent(
                "ContainerUnknown",
                "No se sabe de qué contenedor es esta versión",
            ));
        };
        if source.container().is_none() {
            return Err(permanent(
                "ContainerUnknown",
                "La versión no es de una base de datos en un contenedor",
            ));
        }
        Ok(crate::support::with_source_container(&*self.d.secrets, conn, &source).await?)
    }

    async fn prepare(&self, shared: &Shared<'_>, work: &mut Work) -> Result<(), Failure> {
        self.begin(shared, work, RestorePhase::Preparing).await?;
        let version = self
            .d
            .versions
            .get(work.version_id)
            .await?
            .filter(|v| v.status().is_available())
            .ok_or_else(|| {
                permanent(
                    "VersionUnavailable",
                    "La versión ya no está disponible (se borró o está dañada)",
                )
            })?;
        if !self.d.destination.exists(version.file()).await? {
            return Err(permanent(
                "VersionMissing",
                format!(
                    "La versión `{}` no está en su destino",
                    version.file().file_name()
                ),
            ));
        }
        let stored = version.stored_size().bytes();
        work.version = Some(version);
        shared.check()?;
        let conn = self.connect(&work.target, work.version.as_ref()).await?;
        match &work.target {
            RestoreTarget::Database {
                access,
                database,
                mode,
                ..
            } => {
                let restorer = self.d.registry.restorer(*access)?;
                let exists = restorer.database_exists(&conn, database).await?;
                if !mode.replaces() && exists {
                    return Err(permanent(
                        "DatabaseExists",
                        format!(
                            "La base de datos `{database}` ya existe en el servidor: elige otro nombre"
                        ),
                    ));
                }
                if mode.replaces() && !exists {
                    return Err(permanent(
                        "DatabaseNotFound",
                        format!(
                            "La base de datos `{database}` no existe: elige «Crear una BD nueva»"
                        ),
                    ));
                }
                work.db_absent_before = !exists;
            }
            RestoreTarget::LocalFolder { path: root, .. }
            | RestoreTarget::ServerFiles { root, .. } => {
                let writer = self.d.registry.writer(work.target.access())?;
                writer.check_writable(&conn, root).await?;
            }
        }
        self.check_space(work).await?;
        work.conn = Some(conn);
        self.complete(shared, work, RestorePhase::Preparing, stored, 1)
            .await
    }

    /// Fails with `InsufficientSpace` when what the item writes does not fit where it writes
    /// (SDD §10.9). Files restored with a subset are checked by the wizard only (their size
    /// is known once the version is open).
    async fn check_space(&self, work: &Work) -> Result<(), Failure> {
        let (Some(gauge), Some(version)) = (&self.d.space, &work.version) else {
            return Ok(());
        };
        let needed = version.original_size();
        let server = match work.target.server() {
            Some(id) => self.d.servers.get(id).await?,
            None => None,
        };
        let measured = match (&work.target, &server) {
            (RestoreTarget::Database { access, .. }, Some(server)) => {
                gauge.free_for_database(server, *access).await
            }
            (RestoreTarget::ServerFiles { root, subset, .. }, Some(server))
                if subset.is_empty() =>
            {
                gauge.free_at(Some(server), root.as_str()).await
            }
            (RestoreTarget::LocalFolder { path, subset, .. }, _) if subset.is_empty() => {
                gauge.free_at(None, path.as_str()).await
            }
            _ => None,
        };
        match measured {
            Some((path, reading)) if needed > reading.free() => Err(permanent(
                "InsufficientSpace",
                format!(
                    "Se escribirán {} y quedan {} en {path}",
                    crate::format::bytes(needed),
                    crate::format::bytes(reading.free())
                ),
            )),
            _ => Ok(()),
        }
    }

    /// Backs up the resources the job replaces, waits and protects the versions. On failure
    /// every pending item fails and nothing is touched.
    async fn safety_backup(&self, shared: &Shared<'_>, works: &mut [Work]) {
        let (plans, needing): (Vec<PlanId>, Vec<RestoreItemId>) = {
            let job = shared.job.lock().await;
            let plans = job.safety_plans();
            let needing = job
                .items()
                .iter()
                .filter(|i| i.is_alive() && i.needs_safety_backup())
                .map(|i| i.id())
                .collect();
            (plans, needing)
        };
        if plans.is_empty() || needing.is_empty() || shared.cancel.is_cancelled() {
            return;
        }
        for work in works.iter().filter(|w| needing.contains(&w.id)) {
            if let Err(f) = self.begin(shared, work, RestorePhase::SafetyBackup).await {
                tracing::warn!(item = %work.id, error = ?f, "safety backup phase not started");
            }
        }
        match self.run_safety_backups(shared, &plans).await {
            Ok((runs, versions)) => {
                let recorded = shared
                    .update(|job, now| job.record_safety_backup(runs, versions, now))
                    .await;
                if let Err(f) = recorded {
                    tracing::error!(error = ?f, "safety backup not recorded");
                }
                for work in works.iter().filter(|w| needing.contains(&w.id)) {
                    if let Err(f) = self
                        .complete(shared, work, RestorePhase::SafetyBackup, 0, 1)
                        .await
                    {
                        tracing::warn!(item = %work.id, error = ?f, "safety backup phase not completed");
                    }
                }
            }
            Err(failure) => {
                if !matches!(failure, Failure::Cancelled) {
                    tracing::error!(error = ?failure, "Copia previa: falló; no se ha tocado nada");
                }
                for work in works.iter_mut().filter(|w| !w.finished) {
                    self.end_with(shared, work, failure.clone()).await;
                }
            }
        }
    }

    async fn run_safety_backups(
        &self,
        shared: &Shared<'_>,
        plans: &[PlanId],
    ) -> Result<(Vec<RunId>, Vec<VersionId>), Failure> {
        let mut runs = Vec::with_capacity(plans.len());
        for plan in plans {
            let run = match self.d.launcher.launch(*plan).await {
                Ok(run) => run,
                // A backup of the plan is already running: that one is the safety backup.
                Err(AppError::Conflict(ConflictKind::AlreadyRunning)) => self
                    .d
                    .runs
                    .find_active_by_plan(*plan)
                    .await?
                    .map(|r| r.id())
                    .ok_or_else(|| {
                        permanent("SafetyBackupFailed", "No se pudo lanzar la copia previa")
                    })?,
                Err(e) => {
                    return Err(permanent(
                        "SafetyBackupFailed",
                        format!("No se pudo lanzar la copia previa: {e}; no se ha tocado nada"),
                    ));
                }
            };
            tracing::info!(plan_id = %plan, run_id = %run, "Copia previa: lanzada");
            runs.push(run);
        }
        // Wait for every backup.
        let mut pending: Vec<RunId> = runs.clone();
        let mut versions = Vec::with_capacity(runs.len());
        while !pending.is_empty() {
            if shared.cancel.is_cancelled() {
                for run in &pending {
                    self.d.run_executor.cancel(*run);
                }
                return Err(Failure::Cancelled);
            }
            let mut still = Vec::new();
            for run_id in pending {
                let run = self.d.runs.get(run_id).await?.ok_or_else(|| {
                    permanent("SafetyBackupFailed", "La copia previa desapareció")
                })?;
                match run.state() {
                    RunState::Succeeded => {
                        if let Some(v) = run.produced_version() {
                            versions.push(v);
                        }
                    }
                    s if s.is_terminal() => {
                        let why = run
                            .error()
                            .map_or_else(|| s.as_str().to_owned(), |e| e.message().to_owned());
                        return Err(permanent(
                            "SafetyBackupFailed",
                            format!(
                                "La copia previa de «{}» falló ({why}); no se ha tocado nada",
                                run.plan().plan_name()
                            ),
                        ));
                    }
                    _ => still.push(run_id),
                }
            }
            pending = still;
            if !pending.is_empty() {
                let sleep = self.d.sleeper.sleep(SAFETY_POLL);
                let cancelled = shared.cancel.cancelled();
                pin_mut!(sleep, cancelled);
                let _ = select(sleep, cancelled).await;
            }
        }
        // Protect them: they undo the restore.
        for id in &versions {
            let now = self.now();
            if let Some((version, ())) =
                crate::catalog_update::update_version(&*self.d.versions, *id, |version| {
                    version.pin(now)?;
                    Ok(Some(()))
                })
                .await?
            {
                tracing::info!(version_id = %id, file = %version.file().file_name(), "Copia previa: protegida (antes de restaurar)");
            }
        }
        Ok((runs, versions))
    }

    async fn restore_item(
        &self,
        shared: &Shared<'_>,
        work: &mut Work,
    ) -> Result<ItemOutcome, Failure> {
        self.fetch(shared, work).await?;
        self.verify(shared, work).await?;
        match work.target.clone() {
            RestoreTarget::Database { .. } => {
                self.restore_database(shared, work).await?;
                self.validate_database(shared, work).await
            }
            RestoreTarget::LocalFolder { .. } | RestoreTarget::ServerFiles { .. } => {
                self.restore_files(shared, work).await?;
                self.validate_files(shared, work).await
            }
        }
    }

    async fn fetch(&self, shared: &Shared<'_>, work: &mut Work) -> Result<(), Failure> {
        self.begin(shared, work, RestorePhase::Fetching).await?;
        let version = work
            .version
            .clone()
            .ok_or_else(|| Failure::Internal(AppError::Internal("no version prepared".into())))?;
        let size = version.stored_size().bytes();
        // A deduplicated version is read from its repository, only the packs of what is
        // restored (ADR-013 §7): nothing to fetch whole.
        if version.format().is_dedup() {
            return self
                .complete(shared, work, RestorePhase::Fetching, 0, 0)
                .await;
        }
        if let Some(local) = self.d.destination.local_file(version.file()) {
            work.file = Some(local);
            return self
                .complete(shared, work, RestorePhase::Fetching, size, 1)
                .await;
        }
        // A destination that is not a local volume: copy the version to the staging area.
        let run = staging_run(work.id);
        let name = version.file().file_name().to_owned();
        let mut reader = self.d.destination.open(version.file()).await?;
        work.staged = true;
        let mut out = self.d.staging.writer(run, &name).await?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            shared.check()?;
            let n = reader.read(&mut buf).await?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).await?;
            done += n as u64;
            if let Some(sink) = &work.sink {
                sink.publish(RestoreSample {
                    bytes_done: done,
                    bytes_total: Some(size),
                    ..RestoreSample::phase_start(RestorePhase::Fetching)
                });
            }
        }
        out.close().await?;
        drop(out);
        work.file = Some(self.d.staging.path(run, &name).await?);
        self.complete(shared, work, RestorePhase::Fetching, done, 1)
            .await
    }

    async fn verify(&self, shared: &Shared<'_>, work: &mut Work) -> Result<(), Failure> {
        self.begin(shared, work, RestorePhase::Verifying).await?;
        if let Some(version) = work.version.clone().filter(|v| v.format().is_dedup()) {
            // The tree against the registry, and every chunk it names indexed in a present
            // pack; the chunks and each file are checked while they are written.
            let reader = self.d.reader.clone().ok_or_else(|| {
                permanent(
                    "DedupUnavailable",
                    "Esta instalación no puede leer copias incrementales",
                )
            })?;
            let ctx = TransferContext::detached(shared.cancel.clone());
            let entries = reader
                .open(&version, None, &ctx)
                .await
                .map_err(|e| match e {
                    ArchiveError::Corrupt(m) => permanent(
                        "VersionCorrupt",
                        format!(
                            "La versión `{}` no se puede restaurar: {m}",
                            version.file().file_name()
                        ),
                    ),
                    other => other.into(),
                })?;
            let files = entries
                .entries()
                .iter()
                .filter(|e| e.kind == ArchiveEntryKind::File)
                .count() as u64;
            work.archive = Some(entries);
            return self
                .complete(
                    shared,
                    work,
                    RestorePhase::Verifying,
                    version.stored_size().bytes(),
                    files,
                )
                .await;
        }
        let (version, file) = match (&work.version, &work.file) {
            (Some(v), Some(f)) => (v.clone(), f.clone()),
            _ => {
                return Err(Failure::Internal(AppError::Internal(
                    "no version fetched".into(),
                )));
            }
        };
        let size = version.stored_size().bytes();
        let ctx = self.transfer(
            &shared.cancel,
            work,
            RestorePhase::Verifying,
            0,
            Some(size),
            None,
        );
        let verified = self.d.archiver.verify(&file, &ctx).await?;
        if &verified.sha256 != version.sha256() {
            return Err(permanent(
                "ChecksumMismatch",
                format!(
                    "La versión `{}` está dañada: su SHA-256 no coincide con el registro",
                    version.file().file_name()
                ),
            ));
        }
        shared.check()?;
        work.archive = Some(self.d.archives.open(&file).await?);
        self.complete(
            shared,
            work,
            RestorePhase::Verifying,
            verified.size.bytes(),
            verified.entries,
        )
        .await
    }

    async fn restore_database(&self, shared: &Shared<'_>, work: &mut Work) -> Result<(), Failure> {
        self.begin(shared, work, RestorePhase::Restoring).await?;
        let RestoreTarget::Database {
            access,
            database,
            mode,
            tables,
            ..
        } = work.target.clone()
        else {
            return Err(Failure::Internal(AppError::Internal(
                "not a database item".into(),
            )));
        };
        let (archive, conn) = match (&work.archive, &work.conn) {
            (Some(a), Some(c)) => (a, c.clone()),
            _ => {
                return Err(Failure::Internal(AppError::Internal(
                    "item not prepared".into(),
                )));
            }
        };
        let (index, entry) = archive
            .entries()
            .iter()
            .enumerate()
            .find(|(_, e)| {
                e.kind == ArchiveEntryKind::File && crate::support::is_database_entry(&e.path)
            })
            .ok_or_else(|| {
                permanent(
                    "NotADatabaseVersion",
                    "La versión no contiene un volcado de base de datos",
                )
            })?;
        let total = entry.size;
        let sql = archive.read(index).await?;
        let restorer = self.d.registry.restorer(access)?;
        let ctx = self.transfer(
            &shared.cancel,
            work,
            RestorePhase::Restoring,
            0,
            Some(total),
            None,
        );
        // Only a database this restore created may be dropped if it fails: another job or
        // someone else may have created that name since `Preparing` (the restorer then
        // refuses and creates nothing).
        let creation = DatabaseCreation::default();
        let restored = restorer
            .restore_tracked(&conn, &database, &mode, &tables, sql, &ctx, &creation)
            .await;
        work.db_created = !mode.replaces() && creation.created();
        let stats = restored?;
        for w in &stats.warnings {
            tracing::warn!(item = %work.id, "{w}");
        }
        work.warnings = work
            .warnings
            .saturating_add(u32::try_from(stats.warnings.len()).unwrap_or(u32::MAX));
        let (bytes, statements) = (stats.bytes, stats.statements);
        work.db_stats = Some(stats);
        shared.check()?;
        self.complete(shared, work, RestorePhase::Restoring, bytes, statements)
            .await
    }

    async fn validate_database(
        &self,
        shared: &Shared<'_>,
        work: &mut Work,
    ) -> Result<ItemOutcome, Failure> {
        self.begin(shared, work, RestorePhase::Validating).await?;
        let RestoreTarget::Database {
            access,
            database,
            tables: filter,
            ..
        } = work.target.clone()
        else {
            return Err(Failure::Internal(AppError::Internal(
                "not a database item".into(),
            )));
        };
        let (archive, conn, stats) = match (&work.archive, &work.conn, &work.db_stats) {
            (Some(a), Some(c), Some(s)) => (a, c.clone(), s.clone()),
            _ => {
                return Err(Failure::Internal(AppError::Internal(
                    "item not restored".into(),
                )));
            }
        };
        let manifest = archive.manifest().await.ok().flatten().unwrap_or_default();
        let restorer = self.d.registry.restorer(access)?;
        let counts = restorer.count_rows(&conn, &database, &stats.tables).await?;
        let rows: u64 = counts.iter().map(|(_, n)| n).sum();
        let mut warnings = Vec::new();
        if manifest.tables.is_empty() {
            // Versions made before per-table counts: compare the total.
            if matches!(filter, TableFilter::All)
                && let Some(expected) = manifest.total_rows
                && expected != rows
            {
                warnings.push(format!(
                    "La base de datos tiene {} filas y la copia tenía {}",
                    crate::format::integer(rows),
                    crate::format::integer(expected)
                ));
            }
        } else {
            for (table, n) in &counts {
                let expected = manifest
                    .tables
                    .iter()
                    .find(|t| &t.name == table)
                    .and_then(|t| t.rows);
                if let Some(expected) = expected
                    && expected != *n
                    && !manifest.excluded_data.contains(table)
                {
                    warnings.push(format!(
                        "La tabla `{table}` tiene {} filas y la copia tenía {}",
                        crate::format::integer(*n),
                        crate::format::integer(expected)
                    ));
                }
            }
        }
        for w in &warnings {
            tracing::warn!(item = %work.id, "{w}");
        }
        work.warnings = work
            .warnings
            .saturating_add(u32::try_from(warnings.len()).unwrap_or(u32::MAX));
        let checked = u64::try_from(counts.len()).unwrap_or(u64::MAX);
        self.complete(shared, work, RestorePhase::Validating, 0, checked)
            .await?;
        Ok(ItemOutcome {
            items: rows,
            bytes: ByteSize::new(stats.bytes),
            skipped: 0,
        })
    }

    async fn restore_files(&self, shared: &Shared<'_>, work: &mut Work) -> Result<(), Failure> {
        self.begin(shared, work, RestorePhase::Restoring).await?;
        let (root, conflict, subset) = match &work.target {
            RestoreTarget::LocalFolder {
                path,
                conflict,
                subset,
            } => (path.clone(), *conflict, subset.clone()),
            RestoreTarget::ServerFiles {
                root,
                conflict,
                subset,
                ..
            } => (root.clone(), *conflict, subset.clone()),
            RestoreTarget::Database { .. } => {
                return Err(Failure::Internal(AppError::Internal(
                    "not a files item".into(),
                )));
            }
        };
        let (archive, conn) = match (&work.archive, &work.conn) {
            (Some(a), Some(c)) => (a, c.clone()),
            _ => {
                return Err(Failure::Internal(AppError::Internal(
                    "item not prepared".into(),
                )));
            }
        };
        let writer = self.d.registry.writer(work.target.access())?;
        let selected: Vec<(usize, String)> = archive
            .entries()
            .iter()
            .enumerate()
            .filter_map(|(i, e)| {
                let rel = e.path.strip_prefix("files/")?;
                (!rel.is_empty() && selected(rel, &subset)).then(|| (i, rel.to_owned()))
            })
            .collect();
        let files: Vec<&(usize, String)> = selected
            .iter()
            .filter(|(i, _)| archive.entries()[*i].kind == ArchiveEntryKind::File)
            .collect();
        let total_bytes: u64 = files.iter().map(|(i, _)| archive.entries()[*i].size).sum();
        let total_files = u64::try_from(files.len()).unwrap_or(u64::MAX);
        let mut result = FilesResult {
            expected: total_files,
            ..FilesResult::default()
        };
        let today = arka_time::timestamp_to_date(self.now());
        let mut dirs: HashSet<String> = HashSet::new();
        let mut warnings: Vec<String> = Vec::new();
        // Files whose name this target cannot hold, and the first one as an example.
        let mut renamed: (u64, Option<String>) = (0, None);
        for (index, rel) in &selected {
            shared.check()?;
            let entry = &archive.entries()[*index];
            let written_as = writer.renamed(&conn, rel);
            if let Some(name) = &written_as
                && entry.kind == ArchiveEntryKind::File
            {
                renamed.0 += 1;
                renamed.1.get_or_insert_with(|| format!("{rel} → {name}"));
            }
            let target = join(&root, written_as.as_deref().unwrap_or(rel))?;
            match &entry.kind {
                ArchiveEntryKind::Dir => {
                    if dirs.insert(target.as_str().to_owned()) {
                        writer.create_dir_all(&conn, &target).await?;
                    }
                    continue;
                }
                ArchiveEntryKind::Symlink { target: link } => {
                    warnings.push(format!("Enlace simbólico no restaurado: {rel} → {link}"));
                    continue;
                }
                ArchiveEntryKind::File => {}
            }
            if let Some(parent) = parent(&target)
                && dirs.insert(parent.as_str().to_owned())
            {
                writer.create_dir_all(&conn, &parent).await?;
            }
            let dest = match writer.exists(&conn, &target).await? {
                None => target,
                Some(stat) if stat.is_dir => {
                    warnings.push(format!(
                        "{rel}: en el destino hay una carpeta con ese nombre"
                    ));
                    result.failed += 1;
                    continue;
                }
                Some(_) => match conflict {
                    ConflictPolicy::Skip => {
                        result.skipped += 1;
                        continue;
                    }
                    ConflictPolicy::Overwrite => target,
                    ConflictPolicy::KeepBoth => {
                        self.free_name(&*writer, &conn, &target, today).await?
                    }
                },
            };
            let meta = EntryMeta {
                size: Some(entry.size),
                modified: entry.modified,
                unix_mode: entry.unix_mode,
            };
            let base = result.bytes;
            let done = result.written;
            let sink = work.sink.clone();
            let name = rel.clone();
            let ctx = TransferContext::new(shared.cancel.clone(), move |t: Transfer| {
                if let Some(sink) = &sink {
                    sink.publish(RestoreSample {
                        phase: RestorePhase::Restoring,
                        bytes_done: base.saturating_add(t.bytes),
                        bytes_total: Some(total_bytes),
                        items_done: done,
                        items_total: Some(total_files),
                        current_item: Some(name.clone()),
                    });
                }
            });
            let data = archive.read(*index).await?;
            match writer.write_atomic(&conn, &dest, &meta, data, &ctx).await {
                Ok(n) => {
                    result.written += 1;
                    result.bytes = result.bytes.saturating_add(n);
                    result.written_expected_bytes =
                        result.written_expected_bytes.saturating_add(entry.size);
                }
                Err(e) if matches!(e.kind, ConnectorErrorKind::PermissionDenied) => {
                    warnings.push(format!("{rel}: no se pudo escribir ({})", e.message));
                    result.failed += 1;
                }
                Err(e) => return Err(e.into()),
            }
            if let Some(sink) = &work.sink {
                sink.publish(RestoreSample {
                    phase: RestorePhase::Restoring,
                    bytes_done: result.bytes,
                    bytes_total: Some(total_bytes),
                    items_done: result.written,
                    items_total: Some(total_files),
                    current_item: Some(rel.clone()),
                });
            }
        }
        if let (n, Some(example)) = &renamed {
            warnings.push(format!(
                "Windows no admite el nombre de {} ficheros: se guardan con otro ({example})",
                crate::format::integer(*n)
            ));
        }
        for w in &warnings {
            tracing::warn!(item = %work.id, "{w}");
        }
        work.warnings = work
            .warnings
            .saturating_add(u32::try_from(warnings.len()).unwrap_or(u32::MAX));
        work.files = result;
        tracing::info!(
            item = %work.id,
            escritos = result.written,
            saltados = result.skipped,
            "Restauración de ficheros"
        );
        self.complete(
            shared,
            work,
            RestorePhase::Restoring,
            result.bytes,
            result.written,
        )
        .await
    }

    /// `informe (restaurado 2026-11-26).pdf`, `… 2).pdf`… the first free name.
    async fn free_name(
        &self,
        writer: &dyn crate::ports::FileWriter,
        conn: &ResolvedAccess,
        target: &RemotePath,
        today: Date,
    ) -> Result<RemotePath, Failure> {
        let (dir, name) = target
            .as_str()
            .rsplit_once('/')
            .ok_or_else(|| Failure::Internal(AppError::Internal("path without a name".into())))?;
        for attempt in 1..=1000 {
            let candidate =
                RemotePath::new(format!("{dir}/{}", keep_both_name(name, today, attempt)))?;
            if writer.exists(conn, &candidate).await?.is_none() {
                return Ok(candidate);
            }
        }
        Err(permanent(
            "NameTaken",
            format!("No hay un nombre libre para {target}"),
        ))
    }

    async fn validate_files(
        &self,
        shared: &Shared<'_>,
        work: &mut Work,
    ) -> Result<ItemOutcome, Failure> {
        self.begin(shared, work, RestorePhase::Validating).await?;
        let result = work.files;
        let manifest = match &work.archive {
            Some(a) => a.manifest().await.ok().flatten().unwrap_or_default(),
            None => Default::default(),
        };
        let mut warnings = Vec::new();
        if work.target.subset().is_empty()
            && let Some(files) = manifest.files
            && files != result.expected
        {
            warnings.push(format!(
                "La versión tiene {} ficheros y el manifiesto dice {}",
                crate::format::integer(result.expected),
                crate::format::integer(files)
            ));
        }
        if result.written + result.skipped + result.failed != result.expected {
            warnings.push(format!(
                "Se restauraron {} de {} ficheros ({} saltados)",
                crate::format::integer(result.written),
                crate::format::integer(result.expected),
                crate::format::integer(result.skipped)
            ));
        }
        if result.bytes != result.written_expected_bytes {
            warnings.push(format!(
                "Se escribieron {} y se esperaban {}",
                crate::format::bytes(ByteSize::new(result.bytes)),
                crate::format::bytes(ByteSize::new(result.written_expected_bytes))
            ));
        }
        for w in &warnings {
            tracing::warn!(item = %work.id, "{w}");
        }
        work.warnings = work
            .warnings
            .saturating_add(u32::try_from(warnings.len()).unwrap_or(u32::MAX));
        self.complete(
            shared,
            work,
            RestorePhase::Validating,
            result.bytes,
            result.written,
        )
        .await?;
        Ok(ItemOutcome {
            items: result.written,
            bytes: ByteSize::new(result.bytes),
            skipped: result.skipped,
        })
    }

    // --- End of an item ------------------------------------------------------------------

    /// `Cleanup` (always), then `Succeeded`.
    async fn succeed(&self, shared: &Shared<'_>, work: &mut Work, outcome: ItemOutcome) {
        let cleaned = self.cleanup_phase(shared, work, false, false).await;
        let warnings = work.warnings;
        let done = match cleaned {
            Ok(()) => {
                shared
                    .update(|job, now| {
                        job.add_item_warnings(work.id, warnings)?;
                        job.succeed_item(work.id, outcome, now)
                    })
                    .await
            }
            Err(f) => Err(f),
        };
        match done {
            Ok(()) => {
                tracing::info!(item = %work.id, items = outcome.items, avisos = warnings, "Elemento restaurado");
                work.finished = true;
                work.sink = None;
            }
            Err(f) => self.end_with(shared, work, f).await,
        }
    }

    /// `Cleanup` (always), then `Failed` or `Cancelled`.
    async fn end_with(&self, shared: &Shared<'_>, work: &mut Work, failure: Failure) {
        if work.finished {
            return;
        }
        let cancelled = matches!(failure, Failure::Cancelled) || shared.cancel.is_cancelled();
        if let Err(f) = self.cleanup_phase(shared, work, true, cancelled).await {
            tracing::warn!(item = %work.id, error = ?f, "cleanup phase not recorded");
        }
        let warnings = work.warnings;
        let result = if cancelled {
            tracing::info!(item = %work.id, "Elemento cancelado");
            shared
                .update(|job, now| {
                    job.add_item_warnings(work.id, warnings)?;
                    job.cancel_item(work.id, now)
                })
                .await
        } else {
            let error = match failure {
                Failure::Run(e) => e,
                Failure::Internal(e) => {
                    RunError::permanent(code("Internal"), format!("Error interno: {e}"))
                }
                Failure::Cancelled => RunError::cancelled(),
            };
            tracing::error!(item = %work.id, code = %error.code(), "Elemento fallido: {}", error.message());
            shared
                .update(|job, now| {
                    job.add_item_warnings(work.id, warnings)?;
                    job.fail_item(work.id, error, now)
                })
                .await
        };
        if let Err(f) = result {
            tracing::error!(item = %work.id, error = ?f, "item end not recorded");
        }
        work.finished = true;
        work.sink = None;
    }

    /// The `Cleanup` phase of an item: staging copy, and the database a failed `CreateNew`
    /// created. A phase stopped by an error is closed first. Removal problems are logged.
    async fn cleanup_phase(
        &self,
        shared: &Shared<'_>,
        work: &mut Work,
        failed: bool,
        cancelled: bool,
    ) -> Result<(), Failure> {
        let (started, in_cleanup, open) = {
            let job = shared.job.lock().await;
            job.item(work.id).map_or((false, false, false), |i| {
                (
                    i.is_running(),
                    i.current_phase() == Some(RestorePhase::Cleanup),
                    i.phases().iter().any(|p| p.is_open()),
                )
            })
        };
        let run_phase = started && !in_cleanup;
        if run_phase {
            if open {
                shared
                    .update(|job, now| job.interrupt_item_phase(work.id, cancelled, now))
                    .await?;
            }
            shared
                .update(|job, now| job.begin_item_phase(work.id, RestorePhase::Cleanup, now))
                .await?;
            if let Some(sink) = &work.sink {
                sink.publish(RestoreSample::phase_start(RestorePhase::Cleanup));
            }
        }
        let removed = self.cleanup_files(work, failed).await;
        if run_phase {
            shared
                .update(|job, now| {
                    job.complete_item_phase(
                        work.id,
                        RestorePhase::Cleanup,
                        ByteSize::ZERO,
                        removed,
                        now,
                    )
                })
                .await?;
            tracing::info!(item = %work.id, "Limpieza: completada · {removed} elementos");
        }
        Ok(())
    }

    async fn cleanup_files(&self, work: &mut Work, failed: bool) -> u64 {
        let mut removed = 0;
        work.archive = None;
        if work.staged {
            match self.d.staging.cleanup(staging_run(work.id)).await {
                Ok(()) => removed += 1,
                Err(e) => tracing::warn!(error = %e, "staging not removed"),
            }
            work.staged = false;
        }
        if failed
            && work.db_created
            && work.db_absent_before
            && let (
                RestoreTarget::Database {
                    access, database, ..
                },
                Some(conn),
            ) = (&work.target, &work.conn)
        {
            match self.d.registry.restorer(*access) {
                Ok(restorer) => match restorer.drop_database(conn, database).await {
                    Ok(()) => {
                        tracing::warn!(database = %database, "Se borró la base de datos que creó la restauración fallida");
                        removed += 1;
                    }
                    Err(e) => {
                        tracing::error!(database = %database, error = %e, "the database created by the restore was not dropped")
                    }
                },
                Err(e) => tracing::error!(error = %e, "no restorer to drop the database"),
            }
            work.db_created = false;
        }
        removed
    }

    /// After an internal error or a panic of [`Self::execute`]: every pending item fails and
    /// the job ends (best effort; the files of the items are not cleaned up).
    pub async fn abandon(&self, id: RestoreId, message: &str) -> Result<(), AppError> {
        let Some(mut job) = self.d.restores.get(id).await? else {
            return Ok(());
        };
        let now = self.now();
        if job.state() == RestoreState::Queued {
            job.start(now)?;
        }
        if job.state() != RestoreState::Running {
            return Ok(());
        }
        let alive: Vec<RestoreItemId> = job
            .items()
            .iter()
            .filter(|i| i.is_alive())
            .map(|i| i.id())
            .collect();
        for item in alive {
            job.fail_item(
                item,
                RunError::permanent(code("Internal"), format!("Error interno: {message}")),
                now,
            )?;
        }
        job.finish(now)?;
        self.d.restores.save(&mut job).await?;
        Ok(())
    }

    /// After a restart: `Queued` jobs are returned to be submitted again; `Running` ones are
    /// closed (their pending items fail as interrupted).
    pub async fn recover_interrupted(&self) -> Result<Vec<RestoreId>, AppError> {
        let mut resubmit = Vec::new();
        for mut job in self.d.restores.list_active().await? {
            match job.state() {
                RestoreState::Queued => resubmit.push(job.id()),
                RestoreState::Running => {
                    let now = self.now();
                    let alive: Vec<RestoreItemId> = job
                        .items()
                        .iter()
                        .filter(|i| i.is_alive())
                        .map(|i| i.id())
                        .collect();
                    for item in alive {
                        job.fail_item(
                            item,
                            RunError::permanent(
                                code("Interrupted"),
                                "La aplicación se cerró durante la restauración",
                            ),
                            now,
                        )?;
                    }
                    job.finish(now)?;
                    self.d.restores.save(&mut job).await?;
                    tracing::warn!(restore_id = %job.id(), "restore interrupted by a restart");
                }
                _ => {}
            }
        }
        Ok(resubmit)
    }
}

/// Whether `rel` is part of the chosen subset (empty = everything). A pattern that matches a
/// folder selects everything below it. A pattern is also the literal path it was chosen as in
/// the tree of the wizard (`[id].tsx`, `a\b.txt`).
fn selected(rel: &str, subset: &[Glob]) -> bool {
    if subset.is_empty() {
        return true;
    }
    let mut prefix = String::with_capacity(rel.len());
    for (i, part) in rel.split('/').enumerate() {
        if i > 0 {
            prefix.push('/');
        }
        prefix.push_str(part);
        if subset
            .iter()
            .any(|g| g.as_str() == prefix || g.is_match(&prefix))
        {
            return true;
        }
    }
    false
}

fn join(root: &RemotePath, rel: &str) -> Result<RemotePath, Failure> {
    let joined = if root.is_root() {
        format!("/{rel}")
    } else {
        format!("{root}/{rel}")
    };
    // `RemotePath` refuses `..`: a second guard against zip slip.
    Ok(RemotePath::new(joined)?)
}

fn parent(path: &RemotePath) -> Option<RemotePath> {
    let (dir, _) = path.as_str().rsplit_once('/')?;
    RemotePath::new(if dir.is_empty() { "/" } else { dir }).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subsets_select_files_and_folders() {
        let g = |p: &str| Glob::new(p).unwrap();
        assert!(selected("a/b.txt", &[]));
        assert!(selected("src/app/a.php", &[g("src")]));
        assert!(selected("src/app/a.php", &[g("src/**")]));
        assert!(selected("index.php", &[g("*.php")]));
        assert!(!selected("srcx/a", &[g("src")]));
        // Chosen in the tree, not written as a pattern.
        assert!(selected("app/[id]/page.tsx", &[g("app/[id]")]));
        assert!(selected(r"a\b.txt", &[g(r"a\b.txt")]));
        assert!(!selected("docs/a.md", &[g("src"), g("*.php")]));
    }

    #[test]
    fn joins_paths_safely() {
        let root = RemotePath::new("/var/www").unwrap();
        assert_eq!(join(&root, "a/b.txt").unwrap().as_str(), "/var/www/a/b.txt");
        assert_eq!(
            join(&RemotePath::new("/").unwrap(), "a").unwrap().as_str(),
            "/a"
        );
        assert!(join(&root, "../etc/passwd").is_err());
        assert_eq!(
            parent(&RemotePath::new("/var/www/a.txt").unwrap())
                .unwrap()
                .as_str(),
            "/var/www"
        );
        assert_eq!(
            parent(&RemotePath::new("/a.txt").unwrap())
                .unwrap()
                .as_str(),
            "/"
        );
    }
}
