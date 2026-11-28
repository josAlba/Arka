//! `SetEmailPassword`: the password of the SMTP server, to the keychain (never to SQLite).

use std::sync::Arc;

use arka_domain::inventory::SecretRef;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::ports::DailyStore;
use crate::error::AppError;
use crate::ports::SecretStore;

/// The keychain entry of the SMTP password.
pub const EMAIL_PASSWORD_REF: &str = "arka/email/smtp";

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetEmailPassword {
    /// Absent or empty: forget it.
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub password: Option<SecretString>,
}

impl Command for SetEmailPassword {
    type Output = ();
    const NAME: &'static str = "SetEmailPassword";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        if self
            .password
            .as_ref()
            .is_some_and(|p| p.expose_secret().len() > 1024)
        {
            return Err(AppError::Validation(
                arka_domain::DomainError::InvalidValue {
                    field: "email_password",
                    reason: "too long".into(),
                },
            ));
        }
        Ok(())
    }
}

pub struct SetEmailPasswordHandler {
    store: Arc<dyn DailyStore>,
    secrets: Arc<dyn SecretStore>,
}

impl SetEmailPasswordHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            store: daily.store.clone(),
            secrets: ctx.secrets.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetEmailPassword> for SetEmailPasswordHandler {
    async fn handle(&self, cmd: SetEmailPassword) -> Result<(), AppError> {
        let mut settings = self.store.settings().await?;
        let Some(server) = settings.email.as_mut() else {
            return Err(AppError::not_found("email_server", "smtp"));
        };
        let reference = SecretRef::new(EMAIL_PASSWORD_REF)?;
        match cmd.password.filter(|p| !p.expose_secret().is_empty()) {
            Some(password) => {
                self.secrets
                    .put(&reference, &password)
                    .await
                    .map_err(|e| AppError::Unavailable(e.to_string()))?;
                server.password = Some(reference);
            }
            None => {
                let _ = self.secrets.delete(&reference).await;
                server.password = None;
            }
        }
        self.store.save_settings(&settings).await?;
        Ok(())
    }
}
