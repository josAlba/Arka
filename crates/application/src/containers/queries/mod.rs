//! Queries of the Containers context (SDD §9.3). They never change state.

mod get_container_detail;
mod get_container_map;
mod list_databases;
mod list_volumes;
mod metrics_history;
mod preview_membership;

pub use get_container_detail::{GetContainerDetail, GetContainerDetailHandler};
pub use get_container_map::{GetContainerMap, GetContainerMapHandler};
pub use list_databases::{ListContainerDatabases, ListContainerDatabasesHandler};
pub use list_volumes::{ListDockerVolumes, ListDockerVolumesHandler};
pub use metrics_history::{
    GetContainerMetricsHistory, GetContainerMetricsHistoryHandler, window as history_window,
};
pub use preview_membership::{PreviewGroupMembership, PreviewGroupMembershipHandler};

use arka_domain::containers::{
    ContainerState, ContainerStatus, DockerReachability, Membership, ObservedContainer,
};
use arka_domain::inventory::ServerHealth;
use arka_domain::shared::ServerId;

use super::dto::ContainerDto;
use super::ports::ContainerServerRow;
use crate::dto::timestamp;

/// Whether the containers of a server carry live data: monitoring active, no global
/// pause, Docker reachable and the server not offline.
pub(crate) fn is_live(row: &ContainerServerRow, paused: bool, health: ServerHealth) -> bool {
    row.monitoring.is_active()
        && !paused
        && matches!(row.reachability, DockerReachability::Reachable { .. })
        && health != ServerHealth::Offline
}

pub(crate) fn container_dto(
    server: ServerId,
    c: &ObservedContainer,
    live: bool,
    membership: Option<Membership>,
) -> ContainerDto {
    let (exit_code, oom_killed) = match c.state {
        ContainerState::Exited { code, oom_killed } => (Some(code), oom_killed),
        _ => (None, false),
    };
    ContainerDto {
        server_id: server.to_string(),
        id: c.id.to_string(),
        name: c.name.to_string(),
        image: c.image.to_string(),
        project: c.project.as_ref().map(ToString::to_string),
        service: c.service.as_ref().map(ToString::to_string),
        state: c.state.into(),
        exit_code,
        oom_killed,
        health: c.health.into(),
        status: if live {
            c.status().into()
        } else {
            ContainerStatus::NoData.into()
        },
        restarts: c.restarts.count(),
        restart_loop: c.restarts.in_loop(),
        started_at: c.started_at.map(timestamp),
        ports: c.ports.iter().map(ToString::to_string).collect(),
        changed_at: timestamp(c.changed_at),
        group_id: membership.map(|m| m.group.to_string()),
        membership: membership.map(|m| m.reason.into()),
    }
}

#[cfg(test)]
mod tests;
