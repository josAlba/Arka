//! Execution engine pieces that belong to the application: the backup pipeline, retry
//! back-off and the in-memory progress registry. The `RunExecutor` (queue, semaphores,
//! `spawn`) and the scheduler live in the infrastructure.

mod backoff;
pub mod breakdown;
mod failure;
mod index_builder;
mod listing_spill;
mod manifest;
mod pipeline;
mod progress;
mod restore_context;
mod restore_pipeline;
mod restore_progress;

pub use backoff::BackoffPolicy;
pub use pipeline::{BackupPipeline, PipelineDeps, RUN_LOG_SPAN, RunOutcome};
pub use progress::MemoryProgressRegistry;
pub use restore_context::RestoreContext;
pub use restore_pipeline::{RESTORE_CONNECT_TIMEOUT, RestoreDeps, RestorePipeline, SAFETY_POLL};
pub use restore_progress::{RestoreProgress, RestoreSample, RestoreSink};

#[cfg(test)]
mod dedup_pipeline_tests;
#[cfg(test)]
mod pipeline_tests;
#[cfg(test)]
mod restore_pipeline_tests;
#[cfg(test)]
mod volume_pipeline_tests;
