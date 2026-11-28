//! `UpdateDailySettings`: the general run conditions, waking the computer, the report and the
//! e-mail server (each optional). Recorded in the configuration audit.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::daily::DailyContext;
use crate::daily::dto::{
    EmailAlertPrefsDto, EmailServerInput, ReportScheduleDto, RunConditionsInput,
};
use crate::daily::ports::{DailyStore, EmailServer};
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::Clock;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UpdateDailySettings {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub conditions: Option<RunConditionsInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub wake_for_copies: Option<bool>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub report: Option<ReportScheduleDto>,
    /// The SMTP server (its password apart, `SetEmailPassword`).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub email: Option<EmailServerInput>,
    /// Forget the SMTP server (and its password).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub clear_email: bool,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub email_alerts: Option<EmailAlertPrefsDto>,
}

impl Command for UpdateDailySettings {
    type Output = ();
    const NAME: &'static str = "UpdateDailySettings";
    // The store is the key/value table, read by the scheduler at once.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        if let Some(c) = &self.conditions {
            c.parse()?;
        }
        if let Some(r) = &self.report {
            r.parse()?;
        }
        if let Some(e) = &self.email {
            e.validate()?;
        }
        Ok(())
    }
}

pub struct UpdateDailySettingsHandler {
    store: Arc<dyn DailyStore>,
    activity: Arc<dyn ActivityRecorder>,
    secrets: Arc<dyn crate::ports::SecretStore>,
    clock: Arc<dyn Clock>,
}

impl UpdateDailySettingsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, daily: &DailyContext) -> Self {
        Self {
            store: daily.store.clone(),
            activity: daily.activity.clone(),
            secrets: ctx.secrets.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<UpdateDailySettings> for UpdateDailySettingsHandler {
    async fn handle(&self, cmd: UpdateDailySettings) -> Result<(), AppError> {
        let mut settings = self.store.settings().await?;
        let mut changes = Vec::new();
        if let Some(c) = &cmd.conditions {
            let conditions = c.parse()?;
            if conditions != settings.conditions {
                settings.conditions = conditions;
                changes.push("condiciones de ejecución");
            }
        }
        if let Some(wake) = cmd.wake_for_copies
            && wake != settings.wake_for_copies
        {
            settings.wake_for_copies = wake;
            changes.push(if wake {
                "despertar el equipo: activado"
            } else {
                "despertar el equipo: desactivado"
            });
        }
        if let Some(r) = &cmd.report {
            let report = r.parse()?;
            if report != settings.report {
                settings.report = report;
                changes.push("informe periódico");
            }
        }
        if cmd.clear_email {
            if let Some(old) = settings.email.take() {
                if let Some(reference) = old.password {
                    let _ = self.secrets.delete(&reference).await;
                }
                changes.push("email eliminado");
            }
        } else if let Some(e) = &cmd.email {
            let password = settings.email.as_ref().and_then(|s| s.password.clone());
            let server = EmailServer {
                host: e.host.trim().to_owned(),
                port: e.port,
                security: e.security.into(),
                user: e
                    .user
                    .as_ref()
                    .map(|u| u.trim().to_owned())
                    .filter(|u| !u.is_empty()),
                password,
                from: e.from.trim().to_owned(),
                to: e.to.iter().map(|a| a.trim().to_owned()).collect(),
            };
            if settings.email.as_ref() != Some(&server) {
                settings.email = Some(server);
                changes.push("servidor de email");
            }
        }
        if let Some(prefs) = &cmd.email_alerts {
            let prefs = prefs.into();
            if prefs != settings.email_alerts {
                settings.email_alerts = prefs;
                changes.push("avisos por email");
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        self.store.save_settings(&settings).await?;
        if let Err(e) = self
            .activity
            .record(
                self.clock.now(),
                ActivityCategory::Config,
                ActivityLevel::Info,
                "daily.settings_changed",
                format!("Ajustes cambiados: {}", changes.join(", ")),
            )
            .await
        {
            tracing::warn!(error = %e, "activity entry not recorded");
        }
        Ok(())
    }
}
