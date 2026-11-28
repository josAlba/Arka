//! Arka in the background (SDD §14.15, RF-48): the pause of the scheduled copies
//! (`PauseSchedule` / `ResumeSchedule`) and the summary the menu bar icon and its quick panel
//! show (`GetTrayStatus`). The icon, the panel window and the native menu live in the
//! composition root (`app/src/tray`).

pub mod commands;
mod context;
pub mod dto;
pub mod ports;
pub mod queries;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use context::BackgroundContext;

use self::commands::{PauseSchedule, PauseScheduleHandler, ResumeSchedule, ResumeScheduleHandler};
use self::queries::{GetTrayStatus, GetTrayStatusHandler};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::context::AppContext;

/// Registers the commands of Arka in the background.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    background: &BackgroundContext,
) -> CommandBusBuilder {
    builder
        .handler::<PauseSchedule>(Arc::new(PauseScheduleHandler::new(ctx, background)))
        .handler::<ResumeSchedule>(Arc::new(ResumeScheduleHandler::new(ctx, background)))
}

/// Registers the queries of Arka in the background.
#[must_use]
pub fn register_queries(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    background: &BackgroundContext,
) -> QueryBusBuilder {
    builder.handler::<GetTrayStatus>(Arc::new(GetTrayStatusHandler::new(ctx, background)))
}

/// React-query keys to refetch after the pause changes (the panel, the band of the schematic
/// and the activity log).
#[must_use]
pub fn pause_invalidated_keys() -> Vec<Vec<String>> {
    vec![vec!["tray".to_owned()], vec!["activity".to_owned()]]
}
