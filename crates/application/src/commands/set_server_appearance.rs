//! `SetServerAppearance`: colour and icon of a server (SDD §6.10.1). Absent fields inherit
//! (colour of its group or the accent; the default icon of its kind).

use std::sync::Arc;

use arka_domain::shared::{Appearance, ServerId};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::AppearanceDto;
use crate::error::AppError;
use crate::ports::{Clock, ImageRepository, ServerRepository};
use crate::support::{ensure_image_exists, load_server, parse_id, release_image};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetServerAppearance {
    pub server_id: String,
    pub appearance: AppearanceDto,
}

impl Command for SetServerAppearance {
    type Output = ();
    const NAME: &'static str = "SetServerAppearance";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        Appearance::try_from(&self.appearance)?;
        Ok(())
    }
}

pub struct SetServerAppearanceHandler {
    servers: Arc<dyn ServerRepository>,
    images: Arc<dyn ImageRepository>,
    clock: Arc<dyn Clock>,
}

impl SetServerAppearanceHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            images: ctx.images.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetServerAppearance> for SetServerAppearanceHandler {
    async fn handle(&self, cmd: SetServerAppearance) -> Result<(), AppError> {
        let appearance = Appearance::try_from(&cmd.appearance)?;
        ensure_image_exists(&*self.images, appearance.image()).await?;
        let mut server = load_server(&*self.servers, parse_id(&cmd.server_id)?).await?;
        let previous = server.appearance().image();
        server.set_appearance(appearance, self.clock.now());
        self.servers.save(&mut server).await?;
        release_image(&*self.images, previous, appearance.image()).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::shared::{IconKey, IconRef, IdentityColor, PaletteColor};
    use futures::executor::block_on;

    use super::*;
    use crate::dto::{IconRefDto, IdentityColorDto, PaletteColorDto};
    use crate::testing::{TestEnv, mysql_access};

    fn cmd(server: ServerId, appearance: AppearanceDto) -> SetServerAppearance {
        SetServerAppearance {
            server_id: server.to_string(),
            appearance,
        }
    }

    #[test]
    fn sets_colour_and_library_icon() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        block_on(env.commands().dispatch(cmd(
            server.id(),
            AppearanceDto {
                color: Some(IdentityColorDto::Palette {
                    color: PaletteColorDto::Identity7,
                }),
                icon: Some(IconRefDto::Library {
                    key: "store".into(),
                }),
            },
        )))
        .unwrap();
        let a = env.server(server.id()).appearance();
        assert_eq!(
            a.color,
            Some(IdentityColor::Palette(PaletteColor::Identity7))
        );
        assert_eq!(
            a.icon,
            Some(IconRef::Library(IconKey::new("store").unwrap()))
        );
        assert_eq!(env.events_named("ServerAppearanceChanged"), 1);
    }

    #[test]
    fn a_reserved_free_hue_is_shifted() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        block_on(env.commands().dispatch(cmd(
            server.id(),
            AppearanceDto {
                color: Some(IdentityColorDto::Custom { hue: 80 }),
                icon: None,
            },
        )))
        .unwrap();
        let color = env.server(server.id()).appearance().color.unwrap();
        assert_eq!(color.hue(), 110);
    }

    #[test]
    fn unknown_icons_and_images_are_rejected() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let bad_key = AppearanceDto {
            color: None,
            icon: Some(IconRefDto::Library {
                key: "skull".into(),
            }),
        };
        let err = block_on(env.commands().dispatch(cmd(server.id(), bad_key))).unwrap_err();
        assert_eq!(err.code(), "validation");
        let missing = AppearanceDto {
            color: None,
            icon: Some(IconRefDto::Image {
                id: arka_domain::shared::ImageId::new().to_string(),
            }),
        };
        let err = block_on(env.commands().dispatch(cmd(server.id(), missing))).unwrap_err();
        assert_eq!(err.code(), "not_found");
    }

    #[test]
    fn replacing_an_image_deletes_it_when_nobody_uses_it() {
        let env = TestEnv::new();
        let web = env.seed_server("web-01", vec![mysql_access()]);
        let api = env.seed_server("api-02", vec![mysql_access()]);
        let image = env.seed_image(b"logo");
        let with_image = AppearanceDto {
            color: None,
            icon: Some(IconRefDto::Image {
                id: image.to_string(),
            }),
        };
        block_on(env.commands().dispatch(cmd(web.id(), with_image.clone()))).unwrap();
        block_on(env.commands().dispatch(cmd(api.id(), with_image))).unwrap();
        // web drops it: api still uses it.
        block_on(
            env.commands()
                .dispatch(cmd(web.id(), AppearanceDto::default())),
        )
        .unwrap();
        assert!(env.images.contains(image));
        // api drops it ("Quitar"): nobody uses it any more.
        block_on(
            env.commands()
                .dispatch(cmd(api.id(), AppearanceDto::default())),
        )
        .unwrap();
        assert!(!env.images.contains(image));
        assert_eq!(env.server(api.id()).appearance(), Appearance::default());
    }
}
