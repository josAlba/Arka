//! `UpdateDrillSettings`: the global schedule of the drills (on/off, every how many days)
//! and the global test server. Recorded in the configuration audit.

use std::sync::Arc;

use arka_domain::drill::DrillCadence;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::drill::DrillContext;
use crate::drill::convert::engines;
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ports::{Clock, ServerRepository};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UpdateDrillSettings {
    pub enabled: bool,
    pub every_days: u16,
    /// `None`: no test server (only the SQLite conversion).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub test_server_id: Option<String>,
}

impl Command for UpdateDrillSettings {
    type Output = ();
    const NAME: &'static str = "UpdateDrillSettings";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        DrillCadence::every(self.every_days)?;
        if let Some(id) = &self.test_server_id {
            parse_id::<ServerId>(id)?;
        }
        Ok(())
    }
}

pub struct UpdateDrillSettingsHandler {
    servers: Arc<dyn ServerRepository>,
    clock: Arc<dyn Clock>,
    drill: DrillContext,
}

impl UpdateDrillSettingsHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, drill: &DrillContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            clock: ctx.clock.clone(),
            drill: drill.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<UpdateDrillSettings> for UpdateDrillSettingsHandler {
    async fn handle(&self, cmd: UpdateDrillSettings) -> Result<(), AppError> {
        let test_server = match &cmd.test_server_id {
            Some(raw) => {
                let id: ServerId = parse_id(raw)?;
                let server = self
                    .servers
                    .get(id)
                    .await?
                    .ok_or_else(|| AppError::not_found("server", id))?;
                if engines(&server).is_empty() {
                    return Err(AppError::Validation(
                        arka_domain::DomainError::InvalidValue {
                            field: "test_server",
                            reason: "the test server needs a MySQL/MariaDB or PostgreSQL access"
                                .into(),
                        },
                    ));
                }
                Some(id)
            }
            None => None,
        };
        let mut settings = self.drill.store.settings().await?;
        let mut changes = Vec::new();
        if settings.enabled != cmd.enabled {
            changes.push(if cmd.enabled {
                "prueba de restauración activada".to_owned()
            } else {
                "prueba de restauración desactivada".to_owned()
            });
        }
        if settings.every_days != cmd.every_days {
            changes.push(format!("cada {} días", cmd.every_days));
        }
        if settings.test_server != test_server {
            changes.push("servidor de pruebas".to_owned());
        }
        if changes.is_empty() {
            return Ok(());
        }
        settings.enabled = cmd.enabled;
        settings.every_days = cmd.every_days;
        settings.test_server = test_server;
        self.drill.store.save_settings(&settings).await?;
        if let Err(e) = self
            .drill
            .activity
            .record(
                self.clock.now(),
                ActivityCategory::Config,
                ActivityLevel::Info,
                "drill.settings_changed",
                format!("Prueba de restauración: {}", changes.join(", ")),
            )
            .await
        {
            tracing::warn!(error = %e, "activity entry not recorded");
        }
        Ok(())
    }
}
