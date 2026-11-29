//! `ExportConfig` (SDD §9.5): the XML of a selection of the configuration. Reads only; the
//! app writes the file where the user chose.

use std::sync::Arc;

use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::config::SecretsMode;
use crate::ops::config::export::{ExportSources, export_document};
use crate::ops::dto::{ConfigSelectionInput, ExportedConfigDto};
use crate::ops::ports::{ConfigCipher, ConfigCodec};
use crate::ports::{
    Clock, ImageRepository, PlanRepository, SecretStore, ServerGroupRepository, ServerRepository,
    SettingsRepository,
};

/// Smallest password accepted to seal the secrets.
pub const MIN_PASSWORD_CHARS: usize = 8;

/// How the secrets travel: `{ mode: 'exclude' } | { mode: 'encrypt', password }`.
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(
        tag = "mode",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum SecretsModeInput {
    Exclude,
    Encrypt {
        #[cfg_attr(feature = "ipc", specta(type = String))]
        password: SecretString,
    },
}

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ExportConfig {
    pub selection: ConfigSelectionInput,
    pub secrets: SecretsModeInput,
}

impl Query for ExportConfig {
    type Output = ExportedConfigDto;
    const NAME: &'static str = "ExportConfig";

    fn validate(&self) -> Result<(), AppError> {
        if let SecretsModeInput::Encrypt { password } = &self.secrets
            && password.expose_secret().chars().count() < MIN_PASSWORD_CHARS
        {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "password",
                reason: "must have at least 8 characters".to_owned(),
            }
            .into());
        }
        Ok(())
    }
}

pub struct ExportConfigHandler {
    servers: Arc<dyn ServerRepository>,
    groups: Arc<dyn ServerGroupRepository>,
    plans: Arc<dyn PlanRepository>,
    images: Arc<dyn ImageRepository>,
    settings: Arc<dyn SettingsRepository>,
    destinations: Arc<dyn crate::storage::ports::DestinationRepository>,
    daily: Arc<dyn crate::daily::ports::DailyStore>,
    secrets: Arc<dyn SecretStore>,
    cipher: Arc<dyn ConfigCipher>,
    codec: Arc<dyn ConfigCodec>,
    clock: Arc<dyn Clock>,
}

impl ExportConfigHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            groups: ctx.server_groups.clone(),
            plans: ctx.plans.clone(),
            images: ctx.images.clone(),
            settings: ctx.settings.clone(),
            destinations: ops.destinations.clone(),
            daily: ops.daily.clone(),
            secrets: ctx.secrets.clone(),
            cipher: ops.cipher.clone(),
            codec: ops.codec.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ExportConfig> for ExportConfigHandler {
    async fn handle(&self, q: ExportConfig) -> Result<ExportedConfigDto, AppError> {
        let sources = ExportSources {
            servers: &*self.servers,
            groups: &*self.groups,
            plans: &*self.plans,
            images: &*self.images,
            settings: &*self.settings,
            destinations: &*self.destinations,
            daily: &*self.daily,
            secrets: &*self.secrets,
            cipher: &*self.cipher,
            clock: &*self.clock,
        };
        let mode = match q.secrets {
            SecretsModeInput::Exclude => SecretsMode::Exclude,
            SecretsModeInput::Encrypt { password } => SecretsMode::Encrypt(password),
        };
        let (document, counts) = export_document(&sources, &q.selection, &mode).await?;
        let xml = self.codec.encode(&document)?;
        let file_name = format!(
            "arka-config-{}.xml",
            self.clock.now().format("%Y-%m-%d_%H%M%S")
        );
        Ok(ExportedConfigDto {
            xml,
            file_name,
            counts,
        })
    }
}
