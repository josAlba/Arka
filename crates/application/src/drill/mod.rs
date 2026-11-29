//! Restore drills (SDD §10.11, RF-50): periodically, or with "Probar restauración",
//! Arka really restores a version in a temporary place of this computer (or on a test
//! server) and checks that the result matches its index.
//!
//! - [`pipeline::DrillPipeline`]: one drill, from the version to its `VersionDrilled`.
//! - [`scheduler::DrillScheduler`]: which task is due, inside the quiet hours.
//! - [`progress::DrillProgress`]: the drills queued and running (`GetDrillStatus`).
//! - The commands and queries, registered with [`register_commands`] and
//!   [`register_queries`]; the composition root gives the runner (one at a time).

pub mod commands;
mod context;
pub(crate) mod convert;
pub mod dto;
pub mod pipeline;
pub mod ports;
pub mod progress;
pub mod queries;
pub mod scheduler;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use context::DrillContext;

use self::commands::{
    CancelDrill, CancelDrillHandler, SetPlanDrill, SetPlanDrillHandler, StartDrill,
    StartDrillHandler, UpdateDrillSettings, UpdateDrillSettingsHandler,
};
use self::queries::{
    GetDrillSettings, GetDrillSettingsHandler, GetDrillStatus, GetDrillStatusHandler, ListDrills,
    ListDrillsHandler,
};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::context::AppContext;

/// Registers the commands of the drills.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    drill: &DrillContext,
) -> CommandBusBuilder {
    builder
        .handler::<StartDrill>(Arc::new(StartDrillHandler::new(ctx, drill)))
        .handler::<CancelDrill>(Arc::new(CancelDrillHandler::new(drill)))
        .handler::<UpdateDrillSettings>(Arc::new(UpdateDrillSettingsHandler::new(ctx, drill)))
        .handler::<SetPlanDrill>(Arc::new(SetPlanDrillHandler::new(ctx, drill)))
}

/// Registers the queries of the drills.
#[must_use]
pub fn register_queries(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    drill: &DrillContext,
) -> QueryBusBuilder {
    builder
        .handler::<GetDrillSettings>(Arc::new(GetDrillSettingsHandler::new(ctx, drill)))
        .handler::<GetDrillStatus>(Arc::new(GetDrillStatusHandler::new(drill)))
        .handler::<ListDrills>(Arc::new(ListDrillsHandler::new(drill)))
}

/// React-query keys to refetch when a drill is queued, changes phase or ends.
#[must_use]
pub fn status_invalidated_keys() -> Vec<Vec<String>> {
    vec![vec!["drills".to_owned()]]
}

/// React-query keys to refetch after a change of the settings.
#[must_use]
pub fn settings_invalidated_keys() -> Vec<Vec<String>> {
    vec![vec!["drills".to_owned()], vec!["activity".to_owned()]]
}
