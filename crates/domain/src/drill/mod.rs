//! Restore drills (SDD §10.11, RF-50): the verification says a stored version is not
//! corrupt; a drill says it can be **restored**. Periodically (every 30 days per task by
//! default, in the quiet hours) or by hand, Arka really restores a version in a temporary
//! place of this computer (or on a test server) and checks the result against its index.
//!
//! - [`RestoreDrill`]: the record of one drill and its `VersionDrilled` event.
//! - [`schedule`]: the cadence (global and per task), when a drill is due, the test server.
//! - [`sample`]: which files a drill of a files version extracts.
//! - [`compare`]: the rows of the restored tables against the index.

pub mod compare;
mod record;
pub mod sample;
pub mod schedule;
mod values;

pub use compare::{TableComparison, TableMismatch, compare_tables};
pub use record::{DrillParts, MAX_FINDINGS, RestoreDrill};
pub use sample::{SAMPLE_MIN, SAMPLE_PERCENT, choose_sample, sample_size};
pub use schedule::{
    DEFAULT_EVERY_DAYS, DrillCadence, LastDrill, MAX_EVERY_DAYS, PlanCadence, TestServerChoice,
    check_test_server, drill_database, is_drill_database, is_due,
};
pub use values::{DrillMethod, DrillOutcome, DrillSkipReason, DrillTrigger};
