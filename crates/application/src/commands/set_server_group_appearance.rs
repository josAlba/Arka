//! `SetServerGroupAppearance`: colour and icon of a server group (SDD §6.10.1). Its servers
//! without a colour of their own inherit the colour. Recolouring a group is one case of it.

use std::sync::Arc;

use arka_domain::shared::{Appearance, ServerGroupId};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::AppearanceDto;
use crate::error::AppError;
use crate::ports::{Clock, ImageRepository, ServerGroupRepository};
use crate::support::{ensure_image_exists, load_group, parse_id, release_image};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetServerGroupAppearance {
    pub group_id: String,
    pub appearance: AppearanceDto,
}

impl Command for SetServerGroupAppearance {
    type Output = ();
    const NAME: &'static str = "SetServerGroupAppearance";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerGroupId>(&self.group_id)?;
        Appearance::try_from(&self.appearance)?;
        Ok(())
    }
}

pub struct SetServerGroupAppearanceHandler {
    groups: Arc<dyn ServerGroupRepository>,
    images: Arc<dyn ImageRepository>,
    clock: Arc<dyn Clock>,
}

impl SetServerGroupAppearanceHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            groups: ctx.server_groups.clone(),
            images: ctx.images.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetServerGroupAppearance> for SetServerGroupAppearanceHandler {
    async fn handle(&self, cmd: SetServerGroupAppearance) -> Result<(), AppError> {
        let appearance = Appearance::try_from(&cmd.appearance)?;
        ensure_image_exists(&*self.images, appearance.image()).await?;
        let mut group = load_group(&*self.groups, parse_id(&cmd.group_id)?).await?;
        let previous = group.appearance().image();
        group.set_appearance(appearance, self.clock.now());
        self.groups.save(&mut group).await?;
        release_image(&*self.images, previous, appearance.image()).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::shared::{IdentityColor, PaletteColor};
    use futures::executor::block_on;

    use super::*;
    use crate::dto::{IconRefDto, IdentityColorDto, PaletteColorDto};
    use crate::testing::TestEnv;

    #[test]
    fn recolors_and_sets_the_icon() {
        let env = TestEnv::new();
        let group = env.seed_group("Producción");
        let image = env.seed_image(b"logo");
        block_on(env.commands().dispatch(SetServerGroupAppearance {
            group_id: group.id().to_string(),
            appearance: AppearanceDto {
                color: Some(IdentityColorDto::Palette {
                    color: PaletteColorDto::Identity5,
                }),
                icon: Some(IconRefDto::Image {
                    id: image.to_string(),
                }),
            },
        }))
        .unwrap();
        let stored = env.group(group.id()).unwrap();
        assert_eq!(
            stored.color(),
            Some(IdentityColor::Palette(PaletteColor::Identity5))
        );
        assert_eq!(stored.appearance().image(), Some(image));
        assert_eq!(env.events_named("ServerGroupAppearanceChanged"), 1);
        // "Quitar": back to the accent and the default icon; the image is released.
        block_on(env.commands().dispatch(SetServerGroupAppearance {
            group_id: group.id().to_string(),
            appearance: AppearanceDto::default(),
        }))
        .unwrap();
        assert_eq!(env.group(group.id()).unwrap().color(), None);
        assert!(!env.images.contains(image));
    }
}
