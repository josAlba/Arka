//! `DeleteContainerGroup`: its containers go back to "Sin grupo"; the other groups close
//! the gap (same transaction).

use std::sync::Arc;

use arka_domain::containers::{ContainerGroupId, compact_container_groups};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerGroupRepository;
use crate::containers::support::load_group;
use crate::error::AppError;
use crate::ports::Clock;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DeleteContainerGroup {
    pub group_id: String,
}

impl Command for DeleteContainerGroup {
    type Output = ();
    const NAME: &'static str = "DeleteContainerGroup";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ContainerGroupId>(&self.group_id).map(drop)
    }
}

pub struct DeleteContainerGroupHandler {
    groups: Arc<dyn ContainerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl DeleteContainerGroupHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            groups: ctx.groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<DeleteContainerGroup> for DeleteContainerGroupHandler {
    async fn handle(&self, cmd: DeleteContainerGroup) -> Result<(), AppError> {
        let id: ContainerGroupId = parse_id(&cmd.group_id)?;
        let mut group = load_group(&*self.groups, id).await?;
        group.delete(self.clock.now());
        self.groups.delete(&mut group).await?;
        let mut rest = self.groups.list().await?;
        let moved = compact_container_groups(&mut rest);
        for g in rest.iter_mut().filter(|g| moved.contains(&g.id())) {
            self.groups.save(g).await?;
        }
        Ok(())
    }
}
