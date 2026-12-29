//! [`TokioRunExecutor`]: runs queued `BackupRun`s as tokio tasks (ADR-004, SDD §10.1).
//!
//! - One task per run inside a `JoinSet`, each with its own `CancellationToken` (a child of
//!   the executor's root token, so [`TokioRunExecutor::shutdown`] cancels them all).
//! - Concurrency: a per-server semaphore (default 1) is acquired first, then the global one
//!   (default 4), so a run waiting for its server never holds a global slot. Both limits
//!   come from the settings and can be changed while runs are active.
//! - `submit` never blocks: it records the token and spawns the task.
//! - Panic isolation: a panic inside the pipeline is caught; the run is marked `Failed` with
//!   the code `Internal`, its staging folder and the `.partial` files of its plan are removed,
//!   and the other runs carry on.
//! - The pipeline is bound after construction ([`TokioRunExecutor::bind`]): the command
//!   handlers need the executor, so the executor is created first.
//! - Recovery at start-up ([`TokioRunExecutor::recover_interrupted`]): queued runs are
//!   submitted again; a run that died after committing its zip but before recording it gets
//!   its version adopted (see [`super::adopt`]); the rest are closed as interrupted.

use std::any::Any;
use std::collections::{BTreeMap, HashMap};
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Duration;

use arka_application::AppError;
use arka_application::execution::{BackupPipeline, RestorePipeline, RunOutcome};
use arka_application::ports::{
    Clock, DestinationStore, RepoError, RestoreExecutor, RunExecutor, RunRepository, ServerSlot,
    ServerSlots, Settings, SettingsRepository, StagingArea,
};
use arka_domain::catalog::RepositoryPath;
use arka_domain::execution::{BackupRun, ErrorCode, RunError, RunPhase, RunState};
use arka_domain::restore::RestoreState;
use arka_domain::shared::{RestoreId, RunId, ServerId, VersionId};
use async_trait::async_trait;
use futures::FutureExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

/// What the executor runs for each run (the [`BackupPipeline`] in the app).
#[async_trait]
pub trait RunHandler: Send + Sync {
    async fn execute(&self, run: RunId, cancel: CancellationToken) -> Result<RunOutcome, AppError>;
}

#[async_trait]
impl RunHandler for BackupPipeline {
    async fn execute(&self, run: RunId, cancel: CancellationToken) -> Result<RunOutcome, AppError> {
        Self::execute(self, run, cancel).await
    }
}

use super::adopt::{AdoptOutcome, VersionAdopter};

/// What the executor runs for each restore job (the [`RestorePipeline`] in the app).
#[async_trait]
pub trait RestoreHandler: Send + Sync {
    async fn execute(
        &self,
        restore: RestoreId,
        cancel: CancellationToken,
    ) -> Result<RestoreState, AppError>;
    /// After an internal error or a panic: leave the job terminal (best effort).
    async fn abandon(&self, restore: RestoreId, message: &str);
}

#[async_trait]
impl RestoreHandler for RestorePipeline {
    async fn execute(
        &self,
        restore: RestoreId,
        cancel: CancellationToken,
    ) -> Result<RestoreState, AppError> {
        Self::execute(self, restore, cancel).await
    }

    async fn abandon(&self, restore: RestoreId, message: &str) {
        if let Err(e) = Self::abandon(self, restore, message).await {
            tracing::error!(restore_id = %restore, error = %e, "cannot close the abandoned restore");
        }
    }
}

/// A version recovered at start-up for an interrupted run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveredVersion {
    pub run: RunId,
    pub version: VersionId,
}

/// A committed file of an interrupted run that was not coherent and was deleted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscardedFile {
    pub run: RunId,
    pub file: RepositoryPath,
    pub reason: String,
}

/// What [`TokioRunExecutor::recover_interrupted`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Recovery {
    /// Queued runs submitted again.
    pub resubmitted: Vec<RunId>,
    /// Interrupted runs whose version was adopted (they end `Succeeded`).
    pub adopted: Vec<RecoveredVersion>,
    /// Uncataloged files deleted because they were not coherent.
    pub discarded: Vec<DiscardedFile>,
}

/// Concurrency limits (SDD §10.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecutorLimits {
    pub max_concurrent_runs: usize,
    pub max_runs_per_server: usize,
    /// Servers with their own limit instead of `max_runs_per_server` (a slow server can
    /// have a lower one).
    pub per_server: BTreeMap<ServerId, usize>,
}

impl Default for ExecutorLimits {
    fn default() -> Self {
        Self {
            max_concurrent_runs: usize::from(Settings::DEFAULT_MAX_CONCURRENT_RUNS),
            max_runs_per_server: usize::from(Settings::DEFAULT_MAX_RUNS_PER_SERVER),
            per_server: BTreeMap::new(),
        }
    }
}

impl ExecutorLimits {
    /// The limit of one server: its override, or `max_runs_per_server`.
    #[must_use]
    pub fn server_limit(&self, server: ServerId) -> usize {
        self.per_server
            .get(&server)
            .copied()
            .unwrap_or(self.max_runs_per_server)
            .max(1)
    }
}

impl From<&Settings> for ExecutorLimits {
    fn from(s: &Settings) -> Self {
        Self {
            max_concurrent_runs: usize::from(s.max_concurrent_runs),
            max_runs_per_server: usize::from(s.max_runs_per_server),
            per_server: s
                .server_concurrency
                .iter()
                .map(|(id, limit)| (*id, usize::from(*limit)))
                .collect(),
        }
    }
}

/// Ports the executor needs besides the pipeline (recovery after a panic).
#[derive(Clone)]
pub struct ExecutorDeps {
    pub runs: Arc<dyn RunRepository>,
    pub staging: Arc<dyn StagingArea>,
    pub destination: Arc<dyn DestinationStore>,
    pub clock: Arc<dyn Clock>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A resizable semaphore.
struct Limiter {
    sem: Arc<Semaphore>,
    limit: Mutex<usize>,
}

impl Limiter {
    fn new(limit: usize) -> Self {
        let limit = limit.max(1);
        Self {
            sem: Arc::new(Semaphore::new(limit)),
            limit: Mutex::new(limit),
        }
    }

    fn limit(&self) -> usize {
        *lock(&self.limit)
    }

    /// Grows at once; shrinks by forgetting free permits and, for permits in use, as soon
    /// as they are returned.
    fn resize(&self, limit: usize) {
        let limit = limit.max(1);
        let mut current = lock(&self.limit);
        if limit > *current {
            self.sem.add_permits(limit - *current);
        } else if limit < *current {
            let excess = *current - limit;
            let pending = excess - self.sem.forget_permits(excess);
            if pending > 0
                && let Ok(handle) = tokio::runtime::Handle::try_current()
            {
                let sem = self.sem.clone();
                let pending = u32::try_from(pending).unwrap_or(u32::MAX);
                handle.spawn(async move {
                    if let Ok(permits) = sem.acquire_many_owned(pending).await {
                        permits.forget();
                    }
                });
            }
        }
        *current = limit;
    }
}

struct Inner {
    deps: ExecutorDeps,
    handler: OnceLock<Arc<dyn RunHandler>>,
    restore_handler: OnceLock<Arc<dyn RestoreHandler>>,
    /// Restore jobs known to the executor (waiting or executing).
    restores: Mutex<HashMap<RestoreId, CancellationToken>>,
    adopter: OnceLock<Arc<dyn VersionAdopter>>,
    global: Limiter,
    per_server_limit: AtomicUsize,
    /// Overrides of `per_server_limit` (`ExecutorLimits::per_server`).
    overrides: Mutex<BTreeMap<ServerId, usize>>,
    servers: Mutex<HashMap<ServerId, Arc<Limiter>>>,
    /// Runs known to the executor (waiting for a slot or executing).
    active: Mutex<HashMap<RunId, CancellationToken>>,
    tasks: Mutex<JoinSet<()>>,
    stopping: AtomicBool,
    root: CancellationToken,
}

/// The [`RunExecutor`] of the app.
#[derive(Clone)]
pub struct TokioRunExecutor {
    inner: Arc<Inner>,
}

impl std::fmt::Debug for TokioRunExecutor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokioRunExecutor")
            .field("limits", &self.limits())
            .field("active", &self.active_runs())
            .finish_non_exhaustive()
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

fn code(raw: &str) -> ErrorCode {
    ErrorCode::new(raw).unwrap_or_else(|_| RunError::cancelled().code().clone())
}

impl TokioRunExecutor {
    /// An executor without a pipeline yet: call [`Self::bind`] before submitting.
    #[must_use]
    pub fn new(deps: ExecutorDeps, limits: ExecutorLimits) -> Self {
        Self {
            inner: Arc::new(Inner {
                deps,
                handler: OnceLock::new(),
                restore_handler: OnceLock::new(),
                restores: Mutex::new(HashMap::new()),
                adopter: OnceLock::new(),
                global: Limiter::new(limits.max_concurrent_runs),
                per_server_limit: AtomicUsize::new(limits.max_runs_per_server.max(1)),
                overrides: Mutex::new(limits.per_server.clone()),
                servers: Mutex::new(HashMap::new()),
                active: Mutex::new(HashMap::new()),
                tasks: Mutex::new(JoinSet::new()),
                stopping: AtomicBool::new(false),
                root: CancellationToken::new(),
            }),
        }
    }

    /// Reads the limits from the settings.
    pub async fn from_settings(
        deps: ExecutorDeps,
        settings: &dyn SettingsRepository,
    ) -> Result<Self, RepoError> {
        let limits = ExecutorLimits::from(&settings.get().await?);
        Ok(Self::new(deps, limits))
    }

    /// The restore pipeline (or any [`RestoreHandler`]). Only once.
    pub fn bind_restore(&self, handler: Arc<dyn RestoreHandler>) -> Result<(), AppError> {
        self.inner
            .restore_handler
            .set(handler)
            .map_err(|_| AppError::Internal("the executor already has a restore pipeline".into()))
    }

    /// Restore jobs waiting or executing.
    #[must_use]
    pub fn active_restores(&self) -> Vec<RestoreId> {
        lock(&self.inner.restores).keys().copied().collect()
    }

    /// Second construction phase: the pipeline (or any [`RunHandler`]). Only once.
    pub fn bind(&self, handler: Arc<dyn RunHandler>) -> Result<(), AppError> {
        self.inner
            .handler
            .set(handler)
            .map_err(|_| AppError::Internal("the executor is already bound".into()))
    }

    /// Recovers the versions of runs interrupted between the commit and the registry
    /// (optional; without it those runs are closed as interrupted). Only the first call counts.
    pub fn set_adopter(&self, adopter: Arc<dyn VersionAdopter>) {
        if self.inner.adopter.set(adopter).is_err() {
            tracing::warn!("the executor already has a version adopter");
        }
    }

    #[must_use]
    pub fn limits(&self) -> ExecutorLimits {
        ExecutorLimits {
            max_concurrent_runs: self.inner.global.limit(),
            max_runs_per_server: self.inner.per_server_limit.load(Ordering::SeqCst),
            per_server: lock(&self.inner.overrides).clone(),
        }
    }

    /// Applies new limits to waiting and future runs (running ones keep their slot).
    pub fn set_limits(&self, limits: ExecutorLimits) {
        self.inner.global.resize(limits.max_concurrent_runs);
        let per_server = limits.max_runs_per_server.max(1);
        self.inner
            .per_server_limit
            .store(per_server, Ordering::SeqCst);
        *lock(&self.inner.overrides) = limits.per_server.clone();
        for (server, limiter) in lock(&self.inner.servers).iter() {
            limiter.resize(limits.server_limit(*server));
        }
        tracing::info!(?limits, "executor limits updated");
    }

    /// Re-reads the limits (after `UpdateSettings`).
    pub async fn reload_settings(
        &self,
        settings: &dyn SettingsRepository,
    ) -> Result<(), RepoError> {
        self.set_limits(ExecutorLimits::from(&settings.get().await?));
        Ok(())
    }

    /// Runs waiting for a slot or executing.
    #[must_use]
    pub fn active_runs(&self) -> Vec<RunId> {
        lock(&self.inner.active).keys().copied().collect()
    }

    /// Fixes the runs left unfinished by a previous process (crash or forced quit): `Queued`
    /// runs are submitted again; a run interrupted in `Cataloging` gets its committed version
    /// adopted ([`Self::set_adopter`]) and ends `Succeeded`; the other `Running` / `Retrying`
    /// ones are marked `Failed` (`Interrupted`) and `Cancelling` ones `Cancelled`, after
    /// removing their files. Call it once at start-up, after [`Self::bind`].
    pub async fn recover_interrupted(&self) -> Result<Recovery, AppError> {
        let mut recovery = Recovery::default();
        for run in self.inner.deps.runs.list_active().await? {
            if lock(&self.inner.active).contains_key(&run.id()) {
                continue;
            }
            if run.state() == RunState::Queued {
                RunExecutor::submit(self, run.id())?;
                recovery.resubmitted.push(run.id());
            } else {
                let run = match self.adopt(run, &mut recovery).await {
                    Some(run) => run,
                    None => continue,
                };
                tracing::warn!(run_id = %run.id(), state = run.state().as_str(), "run interrupted by a restart");
                self.inner
                    .close_abandoned(
                        run,
                        "Interrupted",
                        "La aplicación se cerró durante la copia",
                    )
                    .await;
            }
        }
        Ok(recovery)
    }

    /// Tries to adopt the version of an interrupted run. `None` when the run ended
    /// `Succeeded`; otherwise the run, still to be closed as interrupted.
    async fn adopt(&self, mut run: BackupRun, recovery: &mut Recovery) -> Option<BackupRun> {
        let Some(adopter) = self.inner.adopter.get().cloned() else {
            return Some(run);
        };
        let (version, size) = match adopter.adopt(&run).await {
            Ok(AdoptOutcome::Nothing | AdoptOutcome::Unconfirmed { .. }) => return Some(run),
            Ok(AdoptOutcome::Discarded { file, reason }) => {
                recovery.discarded.push(DiscardedFile {
                    run: run.id(),
                    file,
                    reason,
                });
                return Some(run);
            }
            Ok(
                AdoptOutcome::Adopted { version, size, .. }
                | AdoptOutcome::AlreadyRecorded { version, size },
            ) => (version, size),
            Err(e) => {
                tracing::warn!(run_id = %run.id(), error = %e, "version adoption failed");
                return Some(run);
            }
        };
        let now = self.inner.deps.clock.now();
        // The run died in `Storing` (the file was delivered) or in `Cataloging`: close the
        // phases it left open, as the pipeline would have done.
        let closed = (|| {
            if !run.phase_completed(RunPhase::Storing) {
                run.complete_phase(RunPhase::Storing, size, 1, now)?;
            }
            if run.current_phase() == Some(RunPhase::Storing) {
                run.begin_phase(RunPhase::Cataloging, now)?;
            }
            if !run.phase_completed(RunPhase::Cataloging) {
                run.complete_phase(RunPhase::Cataloging, size, 1, now)?;
            }
            // It may have died later, in the retention or the cleanup.
            run.settle_phases(now);
            run.succeed(version, now)
        })();
        if let Err(e) = closed {
            tracing::error!(run_id = %run.id(), error = %e, "adopted version but cannot close the run");
            return Some(run);
        }
        if let Err(e) = self.inner.deps.runs.save(&mut run).await {
            tracing::error!(run_id = %run.id(), error = %e, "cannot record the recovered run");
            return None;
        }
        if let Err(e) = self.inner.deps.staging.cleanup(run.id()).await {
            tracing::warn!(run_id = %run.id(), error = %e, "staging not removed");
        }
        tracing::info!(run_id = %run.id(), version_id = %version, "interrupted run recovered");
        recovery.adopted.push(RecoveredVersion {
            run: run.id(),
            version,
        });
        None
    }

    /// Stops accepting runs, cancels every run and waits up to `grace` for their cleanup.
    /// Returns `false` if some task had to be aborted.
    pub async fn shutdown(&self, grace: Duration) -> bool {
        let mut tasks = {
            let mut tasks = lock(&self.inner.tasks);
            self.inner.stopping.store(true, Ordering::SeqCst);
            std::mem::take(&mut *tasks)
        };
        self.inner.root.cancel();
        let drained = tokio::time::timeout(grace, async {
            while let Some(res) = tasks.join_next().await {
                if let Err(e) = res {
                    tracing::error!(error = %e, "run task failed");
                }
            }
        })
        .await
        .is_ok();
        if !drained {
            tracing::warn!("runs did not finish in time; aborting them");
            tasks.abort_all();
            while tasks.join_next().await.is_some() {}
        }
        drained
    }
}

/// Restore jobs run in the same task set as the backups (shutdown cancels and drains them)
/// and take the same server slots (SDD §10.7).
impl RestoreExecutor for TokioRunExecutor {
    fn submit(&self, restore: RestoreId) -> Result<(), AppError> {
        let handler = self.inner.restore_handler.get().cloned().ok_or_else(|| {
            AppError::Unavailable("executor not bound to a restore pipeline".into())
        })?;
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| AppError::Unavailable("no async runtime".into()))?;
        let mut tasks = lock(&self.inner.tasks);
        if self.inner.stopping.load(Ordering::SeqCst) {
            return Err(AppError::Unavailable("executor stopped".into()));
        }
        let token = {
            let mut active = lock(&self.inner.restores);
            if active.contains_key(&restore) {
                return Ok(());
            }
            let token = self.inner.root.child_token();
            active.insert(restore, token.clone());
            token
        };
        let inner = self.inner.clone();
        tasks.spawn_on(
            async move {
                let outcome = AssertUnwindSafe(handler.execute(restore, token))
                    .catch_unwind()
                    .await;
                match outcome {
                    Ok(Ok(state)) => {
                        tracing::debug!(restore_id = %restore, state = state.as_str(), "restore done");
                    }
                    Ok(Err(e)) => {
                        tracing::error!(restore_id = %restore, error = %e, "restore ended with an internal error");
                        handler.abandon(restore, &e.to_string()).await;
                    }
                    Err(payload) => {
                        let message = panic_message(&*payload);
                        tracing::error!(restore_id = %restore, panic = %message, "restore panicked");
                        handler.abandon(restore, &message).await;
                    }
                }
                lock(&inner.restores).remove(&restore);
            },
            &runtime,
        );
        tracing::debug!(restore_id = %restore, "restore submitted");
        Ok(())
    }

    fn cancel(&self, restore: RestoreId) -> bool {
        match lock(&self.inner.restores).get(&restore) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }
}

#[async_trait]
impl ServerSlots for TokioRunExecutor {
    async fn acquire(&self, server: ServerId) -> ServerSlot {
        match self.inner.acquire(server).await {
            Some(permits) => ServerSlot::new(permits),
            // The semaphores are never closed; nothing to hold.
            None => ServerSlot::new(()),
        }
    }
}

impl RunExecutor for TokioRunExecutor {
    fn submit(&self, run: RunId) -> Result<(), AppError> {
        let handler = self
            .inner
            .handler
            .get()
            .cloned()
            .ok_or_else(|| AppError::Unavailable("executor not bound to a pipeline".into()))?;
        let runtime = tokio::runtime::Handle::try_current()
            .map_err(|_| AppError::Unavailable("no async runtime".into()))?;
        let mut tasks = lock(&self.inner.tasks);
        if self.inner.stopping.load(Ordering::SeqCst) {
            return Err(AppError::Unavailable("executor stopped".into()));
        }
        let token = {
            let mut active = lock(&self.inner.active);
            if active.contains_key(&run) {
                return Ok(());
            }
            let token = self.inner.root.child_token();
            active.insert(run, token.clone());
            token
        };
        let inner = self.inner.clone();
        tasks.spawn_on(inner.run_one(run, token, handler), &runtime);
        while let Some(done) = tasks.try_join_next() {
            if let Err(e) = done {
                tracing::error!(error = %e, "run task failed");
            }
        }
        tracing::debug!(run_id = %run, "run submitted");
        Ok(())
    }

    fn cancel(&self, run: RunId) -> bool {
        match lock(&self.inner.active).get(&run) {
            Some(token) => {
                token.cancel();
                true
            }
            None => false,
        }
    }
}

impl Inner {
    fn server_limiter(&self, server: ServerId) -> Arc<Limiter> {
        lock(&self.servers)
            .entry(server)
            .or_insert_with(|| {
                let limit = lock(&self.overrides)
                    .get(&server)
                    .copied()
                    .unwrap_or_else(|| self.per_server_limit.load(Ordering::SeqCst));
                Arc::new(Limiter::new(limit))
            })
            .clone()
    }

    async fn acquire(
        &self,
        server: ServerId,
    ) -> Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
        let server_permit = self
            .server_limiter(server)
            .sem
            .clone()
            .acquire_owned()
            .await
            .ok()?;
        let global_permit = self.global.sem.clone().acquire_owned().await.ok()?;
        Some((server_permit, global_permit))
    }

    async fn run_one(
        self: Arc<Self>,
        run_id: RunId,
        token: CancellationToken,
        handler: Arc<dyn RunHandler>,
    ) {
        let server = match self.deps.runs.get(run_id).await {
            Ok(Some(run)) => Some(run.plan().server_id()),
            Ok(None) => None,
            Err(e) => {
                tracing::error!(run_id = %run_id, error = %e, "cannot load the run");
                None
            }
        };
        if let Some(server) = server {
            // A cancelled run does not wait for a slot: the pipeline records the cancellation.
            let permits = tokio::select! {
                biased;
                () = token.cancelled() => None,
                permits = self.acquire(server) => permits,
            };
            let outcome = AssertUnwindSafe(handler.execute(run_id, token.clone()))
                .catch_unwind()
                .await;
            drop(permits);
            match outcome {
                Ok(Ok(outcome)) => tracing::debug!(run_id = %run_id, ?outcome, "run done"),
                Ok(Err(e)) => {
                    tracing::error!(run_id = %run_id, error = %e, "run ended with an internal error")
                }
                Err(payload) => {
                    let message = panic_message(&*payload);
                    tracing::error!(run_id = %run_id, panic = %message, "run panicked");
                    self.recover_from_panic(run_id, &message).await;
                }
            }
        } else {
            tracing::warn!(run_id = %run_id, "submitted run not found");
        }
        lock(&self.active).remove(&run_id);
    }

    async fn recover_from_panic(&self, run_id: RunId, message: &str) {
        match self.deps.runs.get(run_id).await {
            Ok(Some(run)) => {
                self.close_abandoned(
                    run,
                    "Internal",
                    &format!("Error interno: la copia se interrumpió ({message})"),
                )
                .await;
            }
            Ok(None) => {}
            Err(e) => tracing::error!(run_id = %run_id, error = %e, "cannot load the panicked run"),
        }
    }

    /// Removes the files of a run that will not continue and leaves it terminal:
    /// `Failed(code)`, or `Cancelled` if a cancellation was in progress.
    async fn close_abandoned(&self, mut run: BackupRun, error_code: &str, message: &str) {
        if let Err(e) = self.deps.staging.cleanup(run.id()).await {
            tracing::warn!(run_id = %run.id(), error = %e, "staging not removed");
        }
        let subdir = run.plan().repo_subdir();
        if let Err(e) = self.deps.destination.remove_orphans(subdir).await {
            tracing::warn!(run_id = %run.id(), error = %e, "orphan files not removed");
        }
        let now = self.deps.clock.now();
        let error = RunError::permanent(code(error_code), message);
        let closed = match run.state() {
            RunState::Queued => run.start(now).and_then(|()| run.fail(error, now)),
            RunState::Running => run.fail(error, now),
            RunState::Retrying => run.retry(now).and_then(|()| run.fail(error, now)),
            RunState::Cancelling => run.cleanup_done(now),
            _ => return,
        };
        if let Err(e) = closed {
            tracing::error!(run_id = %run.id(), error = %e, "cannot close the run");
            return;
        }
        if let Err(e) = self.deps.runs.save(&mut run).await {
            tracing::error!(run_id = %run.id(), error = %e, "cannot record the closed run");
        }
    }
}
