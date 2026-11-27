//! Execution context: runs of a backup plan and their state machine (SDD §6.4, §10).

mod phase;
mod run;
mod run_error;
mod run_state;
mod snapshot;
mod trigger;

pub use phase::{PhaseOutcome, PhaseRecord, RunPhase};
pub use run::{BackupRun, RunParts, SkipReason};
pub use run_error::{ErrorCode, RunError, RunErrorKind};
pub use run_state::RunState;
pub use snapshot::{PlanSnapshot, PlanSnapshotParts};
pub use trigger::RunTrigger;
