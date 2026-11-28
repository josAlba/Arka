//! Restore context (SDD §6.12): a restore is a **job** with one or more **items**. Restoring
//! a database and its files "at once" is one job with two items.
//!
//! - [`RestoreJob`] is the aggregate; it protects the invariants of §6.12 and records the
//!   phases of every item (§10.7).
//! - [`PointInTimeResolver`] picks, for each resource of a server, the last version created
//!   at or before an instant ("restaurar el servidor a un momento").
//! - [`keep_both_name`] names the copy kept by the `KeepBoth` conflict policy.

mod events;
mod item;
mod job;
mod naming;
mod phase;
mod resolver;
mod state;
mod target;

pub use events::RestoreEvent;
pub use item::{ItemOutcome, RestoreItem, RestoreItemParts};
pub use job::{NewRestoreItem, RestoreJob, RestoreJobParts, SafetyBackup};
pub use naming::keep_both_name;
pub use phase::{RestorePhase, RestorePhaseRecord};
pub use resolver::{Lane, Pick, PointInTimeResolver, Resolution, VersionPoint};
pub use state::{ItemState, RestoreState};
pub use target::{ConflictPolicy, DbRestoreMode, RestoreTarget};
