//! `RenameContainerGroup` (names are unique ignoring case).

use std::sync::Arc;

use arka_domain::containers::{ContainerGroupId, ContainerGroupName};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerGroupRepository;
use crate::containers::support::{ensure_name_free, load_group};
use crate::error::AppError;
use crate::ports::Clock;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RenameContainerGroup {
    pub group_id: String,
    pub name: String,
}

impl Command for RenameContainerGroup {
    type Output = ();
    const NAME: &'static str = "RenameContainerGroup";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ContainerGroupId>(&self.group_id)?;
        ContainerGroupName::new(&self.name)
            .map(drop)
            .map_err(Into::into)
    }
}

pub struct RenameContainerGroupHandler {
    groups: Arc<dyn ContainerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl RenameContainerGroupHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            groups: ctx.groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<RenameContainerGroup> for RenameContainerGroupHandler {
    async fn handle(&self, cmd: RenameContainerGroup) -> Result<(), AppError> {
        let id: ContainerGroupId = parse_id(&cmd.group_id)?;
        let name = ContainerGroupName::new(&cmd.name)?;
        ensure_name_free(&*self.groups, &name, Some(id)).await?;
        let mut group = load_group(&*self.groups, id).await?;
        group.rename(name, self.clock.now());
        if group.has_pending_events() {
            self.groups.save(&mut group).await?;
        }
        Ok(())
    }
}
