//! `ReorderContainerGroups`: every group, in its new order (dragging in the column).

use std::sync::Arc;

use arka_domain::containers::{ContainerGroupId, reorder_container_groups};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerGroupRepository;
use crate::error::AppError;
use crate::ports::{Clock, OutboxWriter};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ReorderContainerGroups {
    pub group_ids: Vec<String>,
}

impl Command for ReorderContainerGroups {
    type Output = ();
    const NAME: &'static str = "ReorderContainerGroups";

    fn validate(&self) -> Result<(), AppError> {
        self.group_ids
            .iter()
            .try_for_each(|id| parse_id::<ContainerGroupId>(id).map(drop))
    }
}

pub struct ReorderContainerGroupsHandler {
    groups: Arc<dyn ContainerGroupRepository>,
    outbox: Arc<dyn OutboxWriter>,
    clock: Arc<dyn Clock>,
}

impl ReorderContainerGroupsHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            groups: ctx.groups.clone(),
            outbox: ctx.outbox.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ReorderContainerGroups> for ReorderContainerGroupsHandler {
    async fn handle(&self, cmd: ReorderContainerGroups) -> Result<(), AppError> {
        let order = cmd
            .group_ids
            .iter()
            .map(|id| parse_id::<ContainerGroupId>(id))
            .collect::<Result<Vec<_>, _>>()?;
        let mut groups = self.groups.list().await?;
        let before: Vec<_> = groups.iter().map(|g| (g.id(), g.position())).collect();
        let Some(event) = reorder_container_groups(&mut groups, &order, self.clock.now())? else {
            return Ok(());
        };
        for group in &mut groups {
            if !before.contains(&(group.id(), group.position())) {
                self.groups.save(group).await?;
            }
        }
        self.outbox.append(vec![event]).await?;
        Ok(())
    }
}
