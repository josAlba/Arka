//! Execution runtime: the run executor (queue, concurrency, cancellation, isolation, recovery
//! after a restart) and the live progress sampler.

mod adopt;
mod executor;
mod progress;
mod run_log;

pub use adopt::{AdoptOutcome, VersionAdopter, ZipVersionAdopter};
pub(crate) use adopt::{contents as manifest_contents, u64_of as manifest_u64};
pub use executor::{
    DiscardedFile, ExecutorDeps, ExecutorLimits, RecoveredVersion, Recovery, RestoreHandler,
    RunHandler, TokioRunExecutor,
};
pub use progress::{PROGRESS_INTERVAL, spawn_progress_sampler};
pub use run_log::{
    FileRunLog, RUN_LOG_MAX_AGE, RUN_LOG_ROTATION_EVERY, spawn_run_log_rotation,
    spawn_run_log_rotation_with_settings,
};

#[cfg(test)]
mod tests;
