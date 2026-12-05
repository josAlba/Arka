//! Small system ports: time, host, power, secrets, progress and the run executor.

use std::any::Any;
use std::time::Duration;

use arka_domain::execution::RunPhase;
use arka_domain::inventory::SecretRef;
use arka_domain::shared::{PlanId, RunId, ServerId};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use secrecy::SecretString;

use super::{SecretError, StoreError};
use crate::dto::{MacModel, PreparingStepDto, RunProgressDto};
use crate::error::AppError;

/// The only source of "now" outside the infrastructure.
pub trait Clock: Send + Sync {
    fn now(&self) -> DateTime<Utc>;
}

/// Waits (retry back-off). Abstracted so tests do not sleep.
#[async_trait]
pub trait Sleeper: Send + Sync {
    async fn sleep(&self, duration: Duration);
}

/// Facts about this Mac.
pub trait SystemInfo: Send + Sync {
    /// The real computer name ("Mac mini de Ana").
    fn host_name(&self) -> String;
    fn model(&self) -> MacModel;
}

/// RAII token of a power assertion: the Mac does not sleep while one is alive.
pub struct PowerAssertion(#[allow(dead_code)] Box<dyn Any + Send>);

impl PowerAssertion {
    /// Wraps the adapter's guard; dropping the assertion drops it.
    pub fn new(guard: impl Any + Send) -> Self {
        Self(Box::new(guard))
    }
}

impl std::fmt::Debug for PowerAssertion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PowerAssertion")
    }
}

/// Prevents the Mac from sleeping while runs are active. Adapters count holders.
pub trait PowerGuard: Send + Sync {
    fn hold(&self, reason: &str) -> PowerAssertion;
}

/// The system keychain. Secrets only travel as [`SecretString`].
#[async_trait]
pub trait SecretStore: Send + Sync {
    /// Creates or replaces the secret.
    async fn put(&self, reference: &SecretRef, secret: &SecretString) -> Result<(), SecretError>;
    async fn get(&self, reference: &SecretRef) -> Result<SecretString, SecretError>;
    /// Idempotent.
    async fn delete(&self, reference: &SecretRef) -> Result<(), SecretError>;
    /// Whether the secret exists, without reading it when the store can tell.
    ///
    /// macOS asks for permission when an app reads the data of a keychain item, but not
    /// when it only asks for its attributes. Callers that need "is a password saved?" (the
    /// `remembered` flag of a destination) use this so listing destinations does not prompt.
    async fn exists(&self, reference: &SecretRef) -> Result<bool, SecretError> {
        match self.get(reference).await {
            Ok(_) => Ok(true),
            Err(SecretError::NotFound(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

/// One progress sample published by a pipeline (counters of the current phase).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressUpdate {
    pub phase: RunPhase,
    pub bytes_done: u64,
    pub bytes_total: Option<u64>,
    pub items_done: u64,
    pub items_total: Option<u64>,
    pub current_item: Option<String>,
    /// What Preparing is doing (`None` in the other phases).
    pub step: Option<PreparingStepDto>,
    /// While walking the source: bytes of the files found (`items_done` counts them).
    pub found_bytes: Option<u64>,
    /// While walking the source: folders read.
    pub found_dirs: Option<u64>,
}

impl ProgressUpdate {
    /// Indeterminate progress at the start of a phase.
    #[must_use]
    pub const fn phase_start(phase: RunPhase) -> Self {
        Self {
            phase,
            bytes_done: 0,
            bytes_total: None,
            items_done: 0,
            items_total: None,
            current_item: None,
            step: None,
            found_bytes: None,
            found_dirs: None,
        }
    }

    /// Preparing, doing `step`.
    #[must_use]
    pub const fn preparing(step: PreparingStepDto) -> Self {
        let mut update = Self::phase_start(RunPhase::Preparing);
        update.step = Some(step);
        update
    }
}

/// Where a run publishes its ephemeral progress (not a domain event, never persisted).
pub trait ProgressSink: Send + Sync {
    /// Reset counters at the start of each attempt of the same run.
    fn begin_attempt(&self, _attempt: u8) {}
    fn publish(&self, update: ProgressUpdate);
    /// The bandwidth limit slowing the current phase down (SDD §10.17; `None` = none). It
    /// lasts until the phase changes.
    fn limit(&self, limit_bps: Option<u64>) {
        let _ = limit_bps;
    }
}

/// In-memory progress of every active run; the UI bridge samples it every 100 ms.
pub trait ProgressRegistry: Send + Sync {
    /// Registers a run and returns its sink.
    fn open(&self, run: RunId, plan: PlanId, server: ServerId) -> std::sync::Arc<dyn ProgressSink>;
    /// Forgets a finished run.
    fn close(&self, run: RunId);
    /// Latest sample of every active run, with throughput and ETA.
    fn snapshot(&self) -> Vec<RunProgressDto>;
}

/// Runs queued `BackupRun`s with the concurrency limits (global + per server).
pub trait RunExecutor: Send + Sync {
    /// Enqueues a `Queued` run; the executor calls `BackupPipeline::execute` when a slot is
    /// free.
    fn submit(&self, run: RunId) -> Result<(), AppError>;
    /// Trips the cancellation token of a run that is queued in the executor or executing.
    /// Returns `false` if the executor does not know the run (the caller then fixes the
    /// stored state itself).
    fn cancel(&self, run: RunId) -> bool;
}

/// Severity of a line of a run log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum RunLogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// One line of the detailed log of a run (SDD §8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunLogLine {
    pub at: DateTime<Utc>,
    pub level: RunLogLevel,
    pub message: String,
}

/// The detailed log of each run (`~/Library/Logs/Arka/runs/<run_id>.log`), written while the
/// run executes and read by `GetRunDetail`.
#[async_trait]
pub trait RunLogReader: Send + Sync {
    /// Where the log of `run` is (it may not exist yet).
    fn location(&self, run: RunId) -> String;
    /// The lines of the log, oldest first (empty if there is none).
    async fn read(&self, run: RunId) -> Result<Vec<RunLogLine>, StoreError>;
}
