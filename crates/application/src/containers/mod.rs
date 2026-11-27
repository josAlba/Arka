//! Containers context (SDD §6.8, §6.9, §9.2, §9.3, §10.5, ADR-010): the commands and queries
//! of the Containers tab, its ports and its contract.
//!
//! Read-only by design: no command acts on a container. `ObserveContainers` and
//! `MarkDockerUnreachable` are internal (only the monitor dispatches them, no IPC).

pub mod commands;
mod context;
pub mod dto;
pub mod ports;
pub mod queries;
mod support;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::sync::Arc;

use arka_domain::containers::{ContainerEvent, InventorySnapshot, UnreachableReason};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

pub use context::ContainersContext;

use self::commands::{
    ChangeContainerGroupAppearance, ChangeContainerGroupAppearanceHandler, CreateContainerGroup,
    CreateContainerGroupHandler, DeleteContainerGroup, DeleteContainerGroupHandler,
    MarkDockerUnreachable, MarkDockerUnreachableHandler, MoveContainerToGroup,
    MoveContainerToGroupHandler, ObserveContainers, ObserveContainersHandler,
    PauseContainerMonitoring, PauseContainerMonitoringHandler, RenameContainerGroup,
    RenameContainerGroupHandler, ReorderContainerGroups, ReorderContainerGroupsHandler,
    ResumeContainerMonitoring, SetContainerGroupSelectors, SetContainerGroupSelectorsHandler,
    SetContainerMonitoring, SetContainerMonitoringHandler,
};
use self::queries::{
    GetContainerDetail, GetContainerDetailHandler, GetContainerMap, GetContainerMapHandler,
    PreviewGroupMembership, PreviewGroupMembershipHandler,
};
use crate::bus::{CommandBus, CommandBusBuilder, QueryBusBuilder};
use crate::error::AppError;

/// Registers the commands of the Containers context.
#[must_use]
pub fn register_commands(builder: CommandBusBuilder, ctx: &ContainersContext) -> CommandBusBuilder {
    let pause = Arc::new(PauseContainerMonitoringHandler::new(ctx));
    builder
        .handler::<CreateContainerGroup>(Arc::new(CreateContainerGroupHandler::new(ctx)))
        .handler::<RenameContainerGroup>(Arc::new(RenameContainerGroupHandler::new(ctx)))
        .handler::<ChangeContainerGroupAppearance>(Arc::new(
            ChangeContainerGroupAppearanceHandler::new(ctx),
        ))
        .handler::<ReorderContainerGroups>(Arc::new(ReorderContainerGroupsHandler::new(ctx)))
        .handler::<SetContainerGroupSelectors>(Arc::new(SetContainerGroupSelectorsHandler::new(
            ctx,
        )))
        .handler::<MoveContainerToGroup>(Arc::new(MoveContainerToGroupHandler::new(ctx)))
        .handler::<DeleteContainerGroup>(Arc::new(DeleteContainerGroupHandler::new(ctx)))
        .handler::<SetContainerMonitoring>(Arc::new(SetContainerMonitoringHandler::new(ctx)))
        .handler::<PauseContainerMonitoring>(pause.clone())
        .handler::<ResumeContainerMonitoring>(pause)
        .handler::<ObserveContainers>(Arc::new(ObserveContainersHandler::new(ctx)))
        .handler::<MarkDockerUnreachable>(Arc::new(MarkDockerUnreachableHandler::new(ctx)))
}

/// Registers the queries of the Containers context.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, ctx: &ContainersContext) -> QueryBusBuilder {
    builder
        .handler::<GetContainerMap>(Arc::new(GetContainerMapHandler::new(ctx)))
        .handler::<PreviewGroupMembership>(Arc::new(PreviewGroupMembershipHandler::new(ctx)))
        .handler::<GetContainerDetail>(Arc::new(GetContainerDetailHandler::new(ctx)))
}

/// React-query keys to refetch after a container event (`['containers', …]` is the tab,
/// its badge and its side panel).
#[must_use]
pub fn invalidated_keys(event: &ContainerEvent) -> Vec<Vec<String>> {
    let containers = vec!["containers".to_owned()];
    let activity = vec!["activity".to_owned()];
    match event {
        // Only the date of the inventory changes.
        ContainerEvent::ContainerInventoryObserved { .. } => vec![containers],
        // The editor shows the mode of the Docker access.
        ContainerEvent::ContainerMonitoringChanged { .. } => {
            vec![containers, vec!["servers".to_owned()], activity]
        }
        _ => vec![containers, activity],
    }
}

/// The monitor reports through the command bus (internal commands, no IPC).
#[async_trait]
impl ports::ContainerObserver for CommandBus {
    async fn observe(&self, server: ServerId, snapshot: InventorySnapshot) -> Result<(), AppError> {
        self.dispatch(ObserveContainers {
            server_id: server,
            snapshot,
        })
        .await
    }

    async fn unreachable(
        &self,
        server: ServerId,
        reason: UnreachableReason,
    ) -> Result<(), AppError> {
        self.dispatch(MarkDockerUnreachable {
            server_id: server,
            reason,
        })
        .await
    }
}
