//! `TestWebhook` ("Probar"): posts a test message to the given URL, or to the stored one.

use std::sync::Arc;

use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::dto::WebhookTestDto;
use crate::ops::notifications::WebhookUrl;
use crate::ops::ports::{
    Notification, NotificationKind, NotificationLevel, NotificationTarget, NotifyError,
    WebhookClient, WebhookMessage,
};
use crate::ports::{Clock, SecretStore, SettingsRepository, SystemInfo};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TestWebhook {
    /// `None`: the stored URL.
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub url: Option<SecretString>,
}

impl Command for TestWebhook {
    type Output = WebhookTestDto;
    const NAME: &'static str = "TestWebhook";
    /// Network I/O, nothing stored.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        if let Some(url) = &self.url {
            WebhookUrl::parse(url)?;
        }
        Ok(())
    }
}

pub struct TestWebhookHandler {
    settings: Arc<dyn SettingsRepository>,
    secrets: Arc<dyn SecretStore>,
    webhook: Arc<dyn WebhookClient>,
    system: Arc<dyn SystemInfo>,
    clock: Arc<dyn Clock>,
}

impl TestWebhookHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            settings: ctx.settings.clone(),
            secrets: ctx.secrets.clone(),
            webhook: ops.webhook.clone(),
            system: ctx.system.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<TestWebhook> for TestWebhookHandler {
    async fn handle(&self, cmd: TestWebhook) -> Result<WebhookTestDto, AppError> {
        let url = match cmd.url {
            Some(url) => url,
            None => {
                let reference = self
                    .settings
                    .get()
                    .await?
                    .webhook
                    .ok_or_else(|| AppError::not_found("webhook", "settings"))?;
                self.secrets.get(&reference).await?
            }
        };
        let host = self.system.host_name();
        let message = WebhookMessage {
            notification: Notification {
                kind: NotificationKind::RunSucceeded,
                level: NotificationLevel::Info,
                title: "Prueba de Arka".to_owned(),
                body: format!("El webhook de Arka en {host} funciona."),
                target: Some(NotificationTarget::Settings),
                count: 1,
                occurred_at: self.clock.now(),
            },
            host,
            test: true,
        };
        Ok(match self.webhook.post(&url, &message).await {
            Ok(status) => WebhookTestDto {
                ok: true,
                status: Some(status),
                error: None,
            },
            Err(NotifyError::Rejected(status)) => WebhookTestDto {
                ok: false,
                status: Some(status),
                error: Some(format!("El servidor respondió HTTP {status}")),
            },
            Err(e) => WebhookTestDto {
                ok: false,
                status: None,
                error: Some(e.to_string()),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;
    use pretty_assertions::assert_eq;

    use super::*;
    use crate::ops::commands::SetWebhook;
    use crate::ops::testing::OpsFakes;
    use crate::testing::TestEnv;

    #[test]
    fn tests_the_typed_or_the_stored_url() {
        let env = TestEnv::new();
        let ops = OpsFakes::new();
        let bus = ops.commands(&env);
        let test = |url: Option<&str>| {
            block_on(bus.dispatch(TestWebhook {
                url: url.map(|u| SecretString::from(u.to_owned())),
            }))
        };
        assert_eq!(
            test(None).unwrap_err().code(),
            "not_found",
            "nothing stored"
        );
        let ok = test(Some("https://hooks.example.com/a")).unwrap();
        assert_eq!(
            ok,
            WebhookTestDto {
                ok: true,
                status: Some(204),
                error: None
            }
        );
        let posted = ops.webhook.posted();
        assert!(posted[0].1.test);
        assert_eq!(posted[0].0, "https://hooks.example.com/a");
        ops.webhook.answer(Err(NotifyError::Rejected(404)));
        let rejected = test(Some("https://hooks.example.com/a")).unwrap();
        assert!(!rejected.ok);
        assert_eq!(rejected.status, Some(404));
        block_on(bus.dispatch(SetWebhook {
            url: Some(SecretString::from(
                "https://stored.example.com/x".to_owned(),
            )),
        }))
        .unwrap();
        ops.webhook.answer(Ok(200));
        assert!(test(None).unwrap().ok);
        assert_eq!(
            ops.webhook.posted().last().unwrap().0,
            "https://stored.example.com/x"
        );
    }
}
