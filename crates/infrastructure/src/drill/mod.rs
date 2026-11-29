//! restore drills (SDD §10.11): the settings, the history, the journal and the
//! read model in SQLite, the SHA-256 of the extracted files, and the runtime (one drill at a
//! time, the scheduler every minute, the start-up purge).

mod digest;
mod reader;
mod runtime;
mod store;

#[cfg(test)]
mod tests;

pub use digest::Sha256FileDigester;
pub use reader::{DrillProjector, SqliteDrillReader};
pub(crate) use reader::{drills_between, latest_by_version};
pub use runtime::{DRILL_SLOTS, DRILL_TICK, LocalTime, TokioDrillRuntime};
pub use store::SqliteDrillStore;
