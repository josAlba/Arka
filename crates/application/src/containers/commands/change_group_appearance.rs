//! `ChangeContainerGroupAppearance`: colour (always one of the identity palette or a free
//! tone) and icon of the library.

use std::sync::Arc;

use arka_domain::containers::ContainerGroupId;
use arka_domain::shared::IdentityColor;
use async_trait::async_trait;

use super::library_icon;
use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerGroupRepository;
use crate::containers::support::load_group;
use crate::dto::{IconRefDto, IdentityColorDto};
use crate::error::AppError;
use crate::ports::Clock;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ChangeContainerGroupAppearance {
    pub group_id: String,
    pub color: IdentityColorDto,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub icon: Option<IconRefDto>,
}

impl Command for ChangeContainerGroupAppearance {
    type Output = ();
    const NAME: &'static str = "ChangeContainerGroupAppearance";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ContainerGroupId>(&self.group_id)?;
        IdentityColor::try_from(self.color)?;
        library_icon(self.icon.as_ref()).map(drop)
    }
}

pub struct ChangeContainerGroupAppearanceHandler {
    groups: Arc<dyn ContainerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl ChangeContainerGroupAppearanceHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            groups: ctx.groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ChangeContainerGroupAppearance> for ChangeContainerGroupAppearanceHandler {
    async fn handle(&self, cmd: ChangeContainerGroupAppearance) -> Result<(), AppError> {
        let id: ContainerGroupId = parse_id(&cmd.group_id)?;
        let mut group = load_group(&*self.groups, id).await?;
        group.change_appearance(
            IdentityColor::try_from(cmd.color)?,
            library_icon(cmd.icon.as_ref())?,
            self.clock.now(),
        );
        if group.has_pending_events() {
            self.groups.save(&mut group).await?;
        }
        Ok(())
    }
}
