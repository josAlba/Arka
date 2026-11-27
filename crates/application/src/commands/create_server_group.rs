//! `CreateServerGroup`: a new server group at the end of the list (SDD §6.10).

use std::sync::Arc;

use arka_domain::inventory::{ServerGroup, ServerGroupName};
use arka_domain::shared::{IdentityColor, PaletteColor, ServerGroupId};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::IdentityColorDto;
use crate::error::AppError;
use crate::ports::{Clock, ServerGroupRepository};
use crate::support::ensure_group_name_free;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CreateServerGroup {
    pub name: String,
    /// `None`: the next tone of the palette.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub color: Option<IdentityColorDto>,
}

impl Command for CreateServerGroup {
    type Output = ServerGroupId;
    const NAME: &'static str = "CreateServerGroup";

    fn validate(&self) -> Result<(), AppError> {
        ServerGroupName::new(&self.name)?;
        self.color.map(IdentityColor::try_from).transpose()?;
        Ok(())
    }
}

pub struct CreateServerGroupHandler {
    groups: Arc<dyn ServerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl CreateServerGroupHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            groups: ctx.server_groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<CreateServerGroup> for CreateServerGroupHandler {
    async fn handle(&self, cmd: CreateServerGroup) -> Result<ServerGroupId, AppError> {
        let name = ServerGroupName::new(&cmd.name)?;
        ensure_group_name_free(&*self.groups, &name, None).await?;
        let count = self.groups.list().await?.len();
        let color = match cmd.color {
            Some(c) => IdentityColor::try_from(c)?,
            None => IdentityColor::Palette(PaletteColor::cycle(count)),
        };
        let position = u32::try_from(count).map_err(|e| AppError::Internal(e.to_string()))?;
        let id = ServerGroupId::new();
        let mut group = ServerGroup::create(id, name, Some(color), position, self.clock.now());
        self.groups.save(&mut group).await?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::error::ConflictKind;
    use crate::testing::TestEnv;

    fn cmd(name: &str) -> CreateServerGroup {
        CreateServerGroup {
            name: name.into(),
            color: None,
        }
    }

    #[test]
    fn creates_at_the_end_with_the_next_tone() {
        let env = TestEnv::new();
        env.seed_group("Producción");
        let id = block_on(env.commands().dispatch(cmd("Clientes"))).unwrap();
        let group = env.group(id).unwrap();
        assert_eq!(group.position(), 1);
        assert_eq!(
            group.color(),
            Some(IdentityColor::Palette(PaletteColor::cycle(1)))
        );
        assert_eq!(env.events_named("ServerGroupCreated"), 1);
        let picked = block_on(env.commands().dispatch(CreateServerGroup {
            name: "Staging".into(),
            color: Some(IdentityColorDto::Custom { hue: 230 }),
        }))
        .unwrap();
        assert_eq!(
            env.group(picked).unwrap().color().map(IdentityColor::hue),
            Some(230)
        );
    }

    #[test]
    fn names_are_unique_ignoring_case() {
        let env = TestEnv::new();
        env.seed_group("Producción");
        let err = block_on(env.commands().dispatch(cmd("PRODUCCIÓN"))).unwrap_err();
        assert_eq!(
            err,
            AppError::Conflict(ConflictKind::NameTaken("PRODUCCIÓN".into()))
        );
        let err = block_on(env.commands().dispatch(cmd("  "))).unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
