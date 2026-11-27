//! Space watch (SDD §10.9, RF-46): the free space of the servers, of this computer and (wave
//! 2B) of the destinations. Measures through the [`ports::SpaceProbe`]s, levels decided by
//! the domain (`SpaceWatch`, `SpaceAssessor`), transitions as events and the last measures in
//! `rm_space`.

pub mod commands;
mod context;
pub mod dto;
pub mod measure;
pub mod ports;
pub mod queries;
mod support;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;

use std::sync::Arc;

use arka_domain::ops::{SpaceEvent, SpaceSubject};
use async_trait::async_trait;

pub use context::{SpaceContext, SpaceDestinations};
pub use measure::SpaceMeasurer;
pub use support::REFRESH_EVERY;

use self::commands::{
    CheckSpaceNow, CheckSpaceNowHandler, ObserveSpace, ObserveSpaceHandler, SetSpaceWatch,
    SetSpaceWatchHandler,
};
use self::dto::SpaceSubjectRefDto;
use self::queries::{GetSpaceOverview, GetSpaceOverviewHandler};
use crate::bus::{CommandBus, CommandBusBuilder, QueryBusBuilder};
use crate::error::AppError;

/// Registers the commands of the space watch.
#[must_use]
pub fn register_commands(builder: CommandBusBuilder, ctx: &SpaceContext) -> CommandBusBuilder {
    builder
        .handler::<ObserveSpace>(Arc::new(ObserveSpaceHandler::new(ctx)))
        .handler::<SetSpaceWatch>(Arc::new(SetSpaceWatchHandler::new(ctx)))
        .handler::<CheckSpaceNow>(Arc::new(CheckSpaceNowHandler::new(ctx)))
}

/// Registers the queries of the space watch.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, ctx: &SpaceContext) -> QueryBusBuilder {
    builder.handler::<GetSpaceOverview>(Arc::new(GetSpaceOverviewHandler::new(ctx)))
}

/// React-query keys to refetch after a space event (`['space']`: the badge, the panel
/// section and the restore wizard).
#[must_use]
pub fn invalidated_keys(event: &SpaceEvent) -> Vec<Vec<String>> {
    let space = vec!["space".to_owned()];
    match event {
        SpaceEvent::SpaceObserved { .. } => vec![space],
        SpaceEvent::SpaceLevelChanged { .. } | SpaceEvent::SpaceWatchChanged { .. } => {
            vec![space, vec!["activity".to_owned()]]
        }
    }
}

/// The monitor measures through the command bus (`CheckSpaceNow`).
#[async_trait]
impl ports::SpaceChecker for CommandBus {
    async fn check(&self, subject: SpaceSubject) -> Result<(), AppError> {
        self.dispatch(CheckSpaceNow {
            subject: SpaceSubjectRefDto::of(subject),
        })
        .await
        .map(|_| ())
    }
}
