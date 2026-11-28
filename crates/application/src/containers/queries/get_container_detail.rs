//! `GetContainerDetail`: the side panel. The live part (ports, mounts, networks, labels and
//! healthcheck; never environment variables) asks the engine only when monitoring is not
//! `Off` and not paused.

use std::sync::Arc;

use arka_domain::containers::{ContainerId, GroupMembershipResolver};
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use super::{container_dto, is_live};
use crate::bus::{Query, QueryHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{
    ContainerBackupPlanRefDto, ContainerDetailDto, ContainerTransitionDto, HealthcheckDto,
    LabelDto, LiveDetailDto, MountDto,
};
use crate::containers::ports::{
    ContainerGroupRepository, ContainerInspector, ContainerMapReader, ContainerMonitoringSwitch,
};
use crate::containers::support::facts;
use crate::dto::timestamp;
use crate::error::AppError;
use crate::ports::SchematicReader;
use crate::support::parse_id;

/// Transitions shown in the panel.
const HISTORY: u32 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetContainerDetail {
    pub server_id: String,
    pub container_id: String,
}

impl Query for GetContainerDetail {
    type Output = ContainerDetailDto;
    const NAME: &'static str = "GetContainerDetail";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        ContainerId::new(&self.container_id)?;
        Ok(())
    }
}

pub struct GetContainerDetailHandler {
    map: Arc<dyn ContainerMapReader>,
    groups: Arc<dyn ContainerGroupRepository>,
    schematic: Arc<dyn SchematicReader>,
    switch: Arc<dyn ContainerMonitoringSwitch>,
    inspector: Arc<dyn ContainerInspector>,
    plans: Arc<dyn crate::ports::PlanRepository>,
}

impl GetContainerDetailHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            map: ctx.map.clone(),
            groups: ctx.groups.clone(),
            schematic: ctx.schematic.clone(),
            switch: ctx.switch.clone(),
            inspector: ctx.inspector.clone(),
            plans: ctx.plans.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetContainerDetail> for GetContainerDetailHandler {
    async fn handle(&self, query: GetContainerDetail) -> Result<ContainerDetailDto, AppError> {
        let server_id: ServerId = parse_id(&query.server_id)?;
        let id = ContainerId::new(&query.container_id)?;
        let row = self
            .map
            .servers()
            .await?
            .into_iter()
            .find(|r| r.server_id == server_id)
            .ok_or_else(|| AppError::not_found("container_server", server_id))?;
        let (_, container) = self
            .map
            .containers()
            .await?
            .into_iter()
            .find(|(s, c)| *s == server_id && c.id == id)
            .ok_or_else(|| AppError::not_found("container", id.short()))?;
        let health = self
            .schematic
            .server(server_id)
            .await?
            .map_or(arka_domain::inventory::ServerHealth::Unknown, |s| s.health);
        let paused = self.switch.paused();
        let live = is_live(&row, paused, health);
        let groups = self.groups.list().await?;
        let membership = GroupMembershipResolver::resolve(&groups, &facts(server_id, &container));
        let history = self
            .map
            .history(server_id, container.name.as_str(), HISTORY)
            .await?
            .into_iter()
            .map(|h| ContainerTransitionDto {
                ts: timestamp(h.ts),
                level: h.level,
                message: h.message,
            })
            .collect();
        // With `Off` or the global pause no connection is opened.
        let (live_detail, live_error) = if row.monitoring.is_active() && !paused {
            match self.inspector.inspect(server_id, &id).await {
                Ok(d) => (
                    Some(LiveDetailDto {
                        ports: d.ports,
                        mounts: d
                            .mounts
                            .into_iter()
                            .map(|m| MountDto {
                                kind: m.kind,
                                source: m.source,
                                destination: m.destination,
                                read_only: m.read_only,
                            })
                            .collect(),
                        networks: d.networks,
                        labels: d
                            .labels
                            .into_iter()
                            .map(|(key, value)| LabelDto { key, value })
                            .collect(),
                        healthcheck: d.healthcheck.map(|h| HealthcheckDto {
                            status: h.status.into(),
                            failing_streak: h.failing_streak,
                            last_output: h.last_output,
                            last_exit_code: h.last_exit_code,
                            last_check_at: h.last_check_at.map(timestamp),
                        }),
                        restart_count: d.restart_count,
                        command: d.command,
                        created_at: d.created_at.map(timestamp),
                    }),
                    None,
                ),
                Err(e) => (None, Some(e.message)),
            }
        } else {
            (None, None)
        };
        // The backup tasks of databases of this container (RF-33): stopping it warns.
        let backup_plans = self
            .plans
            .list_by_server(server_id)
            .await?
            .into_iter()
            .filter(|p| !p.is_deleted())
            .filter_map(|p| {
                let c = p.source().container()?;
                (c.name() == &container.name).then(|| ContainerBackupPlanRefDto {
                    plan_id: p.id().to_string(),
                    name: p.name().to_string(),
                    database: p.source().title().to_owned(),
                })
            })
            .collect();
        Ok(ContainerDetailDto {
            db_engine: arka_domain::tasks::ContainerDbEngine::of_image(container.image.as_str())
                .map(Into::into),
            container: container_dto(server_id, &container, live, membership),
            live: live_detail,
            live_error,
            history,
            backup_plans,
            actions_available: row.monitoring.is_active() && !paused,
        })
    }
}
