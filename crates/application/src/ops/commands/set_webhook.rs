//! `SetWebhook`: stores the webhook URL in the keychain (it usually carries a token) and only
//! its display form in the settings. `None` removes it.

use std::sync::Arc;

use arka_domain::inventory::SecretRef;
use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::notifications::{WEBHOOK_SECRET, WebhookUrl};
use crate::ports::{SecretStore, SettingsRepository};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetWebhook {
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub url: Option<SecretString>,
}

impl Command for SetWebhook {
    type Output = ();
    const NAME: &'static str = "SetWebhook";

    fn validate(&self) -> Result<(), AppError> {
        if let Some(url) = &self.url {
            WebhookUrl::parse(url)?;
        }
        Ok(())
    }
}

pub struct SetWebhookHandler {
    settings: Arc<dyn SettingsRepository>,
    secrets: Arc<dyn SecretStore>,
}

impl SetWebhookHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            settings: ctx.settings.clone(),
            secrets: ctx.secrets.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetWebhook> for SetWebhookHandler {
    async fn handle(&self, cmd: SetWebhook) -> Result<(), AppError> {
        let mut settings = self.settings.get().await?;
        let reference = SecretRef::new(WEBHOOK_SECRET)?;
        match cmd.url {
            Some(raw) => {
                let url = WebhookUrl::parse(&raw)?;
                self.secrets.put(&reference, url.secret()).await?;
                settings.webhook = Some(reference);
                settings.webhook_display = Some(url.display().to_owned());
            }
            None => {
                self.secrets.delete(&reference).await?;
                settings.webhook = None;
                settings.webhook_display = None;
            }
        }
        self.settings.save(&settings).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::queries::GetSettings;
    use crate::testing::TestEnv;

    #[test]
    fn the_url_goes_to_the_keychain() {
        let env = TestEnv::new();
        let bus = crate::ops::testing::OpsFakes::new().commands(&env);
        let set = |url: Option<&str>| {
            block_on(bus.dispatch(SetWebhook {
                url: url.map(|u| SecretString::from(u.to_owned())),
            }))
        };
        set(Some("https://hooks.example.com/services/T0K3N")).unwrap();
        assert_eq!(
            env.secrets.get_sync(WEBHOOK_SECRET).as_deref(),
            Some("https://hooks.example.com/services/T0K3N")
        );
        let s = env.settings.current();
        assert_eq!(
            s.webhook_display.as_deref(),
            Some("https://hooks.example.com/…")
        );
        let dto = block_on(env.queries().ask(GetSettings)).unwrap();
        assert_eq!(
            dto.notifications.webhook.as_deref(),
            Some("https://hooks.example.com/…")
        );
        assert!(!format!("{s:?}").contains("T0K3N"), "never in the settings");
        assert_eq!(set(Some("not a url")).unwrap_err().code(), "validation");
        set(None).unwrap();
        assert_eq!(env.secrets.get_sync(WEBHOOK_SECRET), None);
        assert_eq!(env.settings.current().webhook, None);
    }
}
