//! `TestEmail`: "Enviar email de prueba" with the stored server. Answers the recipients.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::email::{helo_name, smtp_config, test_message};
use crate::daily::ports::{DailyStore, EmailError, EmailSender};
use crate::error::AppError;
use crate::ports::{SecretStore, SystemInfo};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TestEmail {}

impl Command for TestEmail {
    type Output = Vec<String>;
    const NAME: &'static str = "TestEmail";
    const TRANSACTIONAL: bool = false;
}

/// An e-mail error as an application error (its code reaches the UI).
#[must_use]
pub fn email_error(e: &EmailError) -> AppError {
    AppError::Connector {
        transient: matches!(e, EmailError::Connect(_) | EmailError::Timeout),
        code: e.code(),
        message: e.to_string(),
    }
}

pub struct TestEmailHandler {
    store: Arc<dyn DailyStore>,
    sender: Arc<dyn EmailSender>,
    secrets: Arc<dyn SecretStore>,
    system: Arc<dyn SystemInfo>,
}

impl TestEmailHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            store: daily.store.clone(),
            sender: daily.email.clone(),
            secrets: ctx.secrets.clone(),
            system: ctx.system.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<TestEmail> for TestEmailHandler {
    async fn handle(&self, _cmd: TestEmail) -> Result<Vec<String>, AppError> {
        let settings = self.store.settings().await?;
        let server = settings
            .email
            .ok_or_else(|| AppError::not_found("email_server", "smtp"))?;
        let host = self.system.host_name();
        let config = smtp_config(&server, &*self.secrets, helo_name(&host))
            .await
            .map_err(|e| email_error(&e))?;
        let message = test_message(&host, &server.to);
        self.sender
            .send(&config, &message)
            .await
            .map_err(|e| email_error(&e))?;
        Ok(server.to)
    }
}
