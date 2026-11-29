//! Charts (SDD §9.3, §14.3, §17): the history of the runs of a task (`GetPlanStats`) and the
//! growth of what Arka keeps in a destination (`GetStorageGrowth`), over two read models:
//!
//! | Table | Fed by | Rows |
//! |---|---|---|
//! | `rm_plan_stats` | `RunSucceeded`, `RunFailed`, `RunCancelled` (refreshed from `runs`, `run_phases` and `versions`) | one per finished run: outcome, trigger, duration, time per phase, original and stored size, warnings |
//! | `rm_storage_history` | `VersionRecorded`, `VersionDeleted` and the `VersionCopy*` events (refreshed from `version_copies` and `versions`) | one per (destination, version): bytes, when it was stored and when it was deleted |
//!
//! Both are refreshed from the write tables when an event names a run or a version, so the
//! projector is idempotent and a rebuild gives the same rows. The shaping (summaries, daily
//! series, the forecast) is pure ([`series`]) and uses the clock of the query.

pub mod dto;
pub mod ports;
pub mod queries;
pub mod series;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use self::ports::StatsReader;
use self::queries::{GetPlanStats, GetPlanStatsHandler, GetStorageGrowth, GetStorageGrowthHandler};
use crate::bus::QueryBusBuilder;
use crate::ports::Clock;
use crate::space::ports::SpaceReader;

/// What the charts need.
#[derive(Clone)]
pub struct StatsContext {
    pub reader: Arc<dyn StatsReader>,
    /// The last measure of each destination (free space for the forecast).
    pub space: Arc<dyn SpaceReader>,
    pub clock: Arc<dyn Clock>,
}

/// The query keys of the charts an event changes (`['planStats', planId]`,
/// `['storageGrowth']`); they match `ui/src/lib/ipc.ts::queryKeys`.
#[must_use]
pub fn invalidated_keys(event: &arka_domain::DomainEvent) -> Vec<Vec<String>> {
    use arka_domain::DomainEvent as E;
    use arka_domain::storage::StorageEvent as S;
    let growth = || vec!["storageGrowth".to_owned()];
    match event {
        E::RunSucceeded { plan_id, .. }
        | E::RunFailed { plan_id, .. }
        | E::RunCancelled { plan_id, .. } => {
            vec![vec!["planStats".to_owned(), plan_id.to_string()]]
        }
        E::VersionRecorded { .. }
        | E::VersionDeleted { .. }
        | E::Storage(S::VersionCopyStored { .. } | S::VersionCopyDeleted { .. }) => vec![growth()],
        _ => Vec::new(),
    }
}

/// Registers `GetPlanStats` and `GetStorageGrowth`.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, stats: &StatsContext) -> QueryBusBuilder {
    builder
        .handler::<GetPlanStats>(Arc::new(GetPlanStatsHandler::new(stats)))
        .handler::<GetStorageGrowth>(Arc::new(GetStorageGrowthHandler::new(stats)))
}
