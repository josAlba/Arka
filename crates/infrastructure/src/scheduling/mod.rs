//! Planning runtime: the [`Scheduler`] of scheduled plans and the [`HealthMonitor`] of the
//! servers.

mod copy_sync;
mod destination_monitor;
mod health_monitor;
mod scheduler;

pub use copy_sync::{MAX_PARALLEL, SyncHandle, SyncRuntime};
pub use destination_monitor::{DestinationMonitor, DestinationMonitorDeps, REMOTE_EVERY, SETTLE};
pub use health_monitor::{HealthMonitor, ReportObserver};
pub use scheduler::{
    FileFireLog, FireLog, MemoryFireLog, PauseObserver, RunDispatcher, Scheduler, TickReport,
};

#[cfg(test)]
mod tests;
