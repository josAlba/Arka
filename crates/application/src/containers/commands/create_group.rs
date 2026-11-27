//! `CreateContainerGroup`: a new group at the end of the list (SDD §6.9).

use std::sync::Arc;

use arka_domain::containers::{ContainerGroup, ContainerGroupId, ContainerGroupName};
use arka_domain::shared::{IdentityColor, PaletteColor};
use async_trait::async_trait;

use super::library_icon;
use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::ports::ContainerGroupRepository;
use crate::containers::support::ensure_name_free;
use crate::dto::{IconRefDto, IdentityColorDto};
use crate::error::AppError;
use crate::ports::Clock;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CreateContainerGroup {
    pub name: String,
    /// `None`: the next tone of the palette.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub color: Option<IdentityColorDto>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub icon: Option<IconRefDto>,
}

impl Command for CreateContainerGroup {
    type Output = ContainerGroupId;
    const NAME: &'static str = "CreateContainerGroup";

    fn validate(&self) -> Result<(), AppError> {
        ContainerGroupName::new(&self.name)?;
        self.color.map(IdentityColor::try_from).transpose()?;
        library_icon(self.icon.as_ref()).map(drop)
    }
}

pub struct CreateContainerGroupHandler {
    groups: Arc<dyn ContainerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl CreateContainerGroupHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            groups: ctx.groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<CreateContainerGroup> for CreateContainerGroupHandler {
    async fn handle(&self, cmd: CreateContainerGroup) -> Result<ContainerGroupId, AppError> {
        let name = ContainerGroupName::new(&cmd.name)?;
        ensure_name_free(&*self.groups, &name, None).await?;
        let count = self.groups.list().await?.len();
        let color = match cmd.color {
            Some(c) => IdentityColor::try_from(c)?,
            None => IdentityColor::Palette(PaletteColor::cycle(count)),
        };
        let position = u32::try_from(count).map_err(|e| AppError::Internal(e.to_string()))?;
        let id = ContainerGroupId::new();
        let icon = library_icon(cmd.icon.as_ref())?;
        let mut group = ContainerGroup::create(id, name, color, icon, position, self.clock.now());
        self.groups.save(&mut group).await?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::containers::testing::ContainersEnv;
    use crate::error::ConflictKind;

    #[test]
    fn creates_at_the_end_with_the_next_tone_and_unique_names() {
        let env = ContainersEnv::new();
        let first = block_on(env.commands().dispatch(CreateContainerGroup {
            name: "Tienda online".into(),
            color: None,
            icon: Some(IconRefDto::Library {
                key: "store".into(),
            }),
        }))
        .unwrap();
        let second = block_on(env.commands().dispatch(CreateContainerGroup {
            name: "Observabilidad".into(),
            color: None,
            icon: None,
        }))
        .unwrap();
        let g = env.group(second);
        assert_eq!(g.position(), 1);
        assert_eq!(g.color(), IdentityColor::Palette(PaletteColor::cycle(1)));
        assert!(env.group(first).icon().is_some());
        let err = block_on(env.commands().dispatch(CreateContainerGroup {
            name: "TIENDA ONLINE".into(),
            color: None,
            icon: None,
        }))
        .unwrap_err();
        assert!(matches!(
            err,
            AppError::Conflict(ConflictKind::NameTaken(_))
        ));
        assert_eq!(env.events_named("ContainerGroupCreated"), 2);
    }
}
