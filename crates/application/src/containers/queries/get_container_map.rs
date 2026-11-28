//! `GetContainerMap`: the Containers tab (servers with their monitoring mode, compose
//! projects, containers with their last known state, and the user groups). Also feeds the
//! container badge of the schematic: it never opens a connection.

use std::collections::HashMap;
use std::sync::Arc;

use arka_domain::containers::{
    ContainerFacts, ContainerGroup, ContainerStatus, DockerReachability, GroupMembershipResolver,
};
use async_trait::async_trait;

use super::{container_dto, is_live};
use crate::bus::{Query, QueryHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{
    ContainerGroupDto, ContainerMapDto, ContainerServerDto, ContainerStatusDto, ReachabilityDto,
    SelectorDto,
};
use crate::containers::ports::{
    ContainerGroupRepository, ContainerMapReader, ContainerMonitoringSwitch,
};
use crate::containers::support::facts;
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::SchematicReader;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct GetContainerMap;

impl Query for GetContainerMap {
    type Output = ContainerMapDto;
    const NAME: &'static str = "GetContainerMap";
}

pub struct GetContainerMapHandler {
    map: Arc<dyn ContainerMapReader>,
    groups: Arc<dyn ContainerGroupRepository>,
    schematic: Arc<dyn SchematicReader>,
    switch: Arc<dyn ContainerMonitoringSwitch>,
}

impl GetContainerMapHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            map: ctx.map.clone(),
            groups: ctx.groups.clone(),
            schematic: ctx.schematic.clone(),
            switch: ctx.switch.clone(),
        }
    }
}

fn count(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// Index of the rules of a group that match no container.
pub(crate) fn unmatched(group: &ContainerGroup, all: &[ContainerFacts<'_>]) -> Vec<u32> {
    group
        .selectors()
        .iter()
        .enumerate()
        .filter(|(_, s)| !all.iter().any(|c| s.matches(c)))
        .map(|(i, _)| count(i))
        .collect()
}

#[async_trait]
impl QueryHandler<GetContainerMap> for GetContainerMapHandler {
    async fn handle(&self, _query: GetContainerMap) -> Result<ContainerMapDto, AppError> {
        let paused = self.switch.paused();
        let rows = self.map.servers().await?;
        let names: HashMap<_, _> = self
            .schematic
            .servers()
            .await?
            .into_iter()
            .map(|s| (s.id, s))
            .collect();
        let containers = self.map.containers().await?;
        let mut groups = self.groups.list().await?;
        groups.sort_by_key(|g| (g.position(), g.id()));
        let all_facts: Vec<_> = containers.iter().map(|(s, c)| facts(*s, c)).collect();
        let memberships = GroupMembershipResolver::resolve_all(&groups, &all_facts);

        let mut live_of = HashMap::new();
        let mut servers = Vec::new();
        for row in &rows {
            // A server removed (or without the read model yet) is not drawn.
            let Some(server) = names.get(&row.server_id) else {
                continue;
            };
            let live = is_live(row, paused, server.health);
            live_of.insert(row.server_id, live);
            let mine: Vec<_> = containers
                .iter()
                .filter(|(s, _)| *s == row.server_id)
                .map(|(_, c)| c)
                .collect();
            let base: Vec<_> = mine.iter().map(|c| c.status()).collect();
            let status = if live {
                ContainerStatus::worst(base.iter().copied()).unwrap_or(ContainerStatus::NoData)
            } else {
                ContainerStatus::NoData
            };
            let (reachability, engine_version, reason, detail, since) = match &row.reachability {
                DockerReachability::Unknown => (ReachabilityDto::Unknown, None, None, None, None),
                DockerReachability::Reachable { engine_version } => (
                    ReachabilityDto::Reachable,
                    Some(engine_version.clone()),
                    None,
                    None,
                    None,
                ),
                DockerReachability::Unreachable { since, reason } => (
                    ReachabilityDto::Unreachable,
                    None,
                    Some(reason.kind().into()),
                    Some(reason.detail().to_owned()).filter(|d| !d.is_empty()),
                    Some(timestamp(*since)),
                ),
            };
            servers.push(ContainerServerDto {
                id: row.server_id.to_string(),
                name: server.name.clone(),
                host: server.host.clone(),
                health: server.health.into(),
                identity: server.identity(),
                monitoring: row.monitoring.into(),
                via: row.via,
                reachability,
                engine_version,
                unreachable_reason: reason,
                unreachable_detail: detail,
                unreachable_since: since,
                observed_at: row.observed_at.map(timestamp),
                container_count: count(mine.len()),
                running_count: count(mine.iter().filter(|c| c.state.is_running()).count()),
                status: status.into(),
                problem_count: count(base.iter().filter(|s| s.is_problem()).count()),
                live,
            });
        }
        servers.sort_by_key(|s| s.name.to_lowercase());

        let dtos: Vec<_> = containers
            .iter()
            .zip(&memberships)
            .filter(|((s, _), _)| live_of.contains_key(s))
            .map(|((s, c), m)| container_dto(*s, c, live_of.get(s).copied().unwrap_or(false), *m))
            .collect();

        let group_dtos = groups
            .iter()
            .map(|g| {
                let members: Vec<_> = dtos
                    .iter()
                    .filter(|c| c.group_id.as_deref() == Some(&g.id().to_string()))
                    .collect();
                let status = ContainerStatus::worst(
                    containers
                        .iter()
                        .zip(&memberships)
                        .filter(|(_, m)| m.is_some_and(|m| m.group == g.id()))
                        .map(|((s, c), _)| {
                            if live_of.get(s).copied().unwrap_or(false) {
                                c.status()
                            } else {
                                ContainerStatus::NoData
                            }
                        }),
                )
                .unwrap_or(ContainerStatus::NoData);
                ContainerGroupDto {
                    id: g.id().to_string(),
                    name: g.name().to_string(),
                    color: g.color().into(),
                    hue: g.color().hue(),
                    icon: g.icon().map(Into::into),
                    position: g.position(),
                    selectors: g.selectors().iter().map(SelectorDto::from).collect(),
                    unmatched_selectors: unmatched(g, &all_facts),
                    container_count: count(members.len()),
                    running_count: count(
                        members
                            .iter()
                            .filter(|c| {
                                c.state == crate::containers::dto::ContainerStateDto::Running
                            })
                            .count(),
                    ),
                    status: ContainerStatusDto::from(status),
                }
            })
            .collect();
        Ok(ContainerMapDto {
            paused,
            servers,
            groups: group_dtos,
            containers: dtos,
        })
    }
}
