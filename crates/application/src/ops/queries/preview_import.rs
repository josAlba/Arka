//! `PreviewImport` (SDD §9.5): what a configuration file contains and what importing it
//! would do (new, existing and invalid elements). Reads only.

use std::sync::Arc;

use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ops::OpsContext;
use crate::ops::config::import::{Lookup, analyse};
use crate::ops::dto::ImportPreviewDto;
use crate::ops::ports::{ConfigCipher, ConfigCodec};
use crate::ports::{
    Clock, PlanRepository, ServerGroupRepository, ServerRepository, SettingsRepository,
};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PreviewImport {
    pub xml: String,
    /// Opens the encrypted secrets (a wrong one is refused).
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub password: Option<SecretString>,
}

impl Query for PreviewImport {
    type Output = ImportPreviewDto;
    const NAME: &'static str = "PreviewImport";
}

pub struct PreviewImportHandler {
    servers: Arc<dyn ServerRepository>,
    groups: Arc<dyn ServerGroupRepository>,
    plans: Arc<dyn PlanRepository>,
    settings: Arc<dyn SettingsRepository>,
    destinations: Arc<dyn crate::storage::ports::DestinationRepository>,
    codec: Arc<dyn ConfigCodec>,
    cipher: Arc<dyn ConfigCipher>,
    clock: Arc<dyn Clock>,
}

impl PreviewImportHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            groups: ctx.server_groups.clone(),
            plans: ctx.plans.clone(),
            settings: ctx.settings.clone(),
            destinations: ops.destinations.clone(),
            codec: ops.codec.clone(),
            cipher: ops.cipher.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<PreviewImport> for PreviewImportHandler {
    async fn handle(&self, q: PreviewImport) -> Result<ImportPreviewDto, AppError> {
        let document = self.codec.decode(&q.xml)?;
        let lookup = Lookup {
            servers: &*self.servers,
            groups: &*self.groups,
            plans: &*self.plans,
            settings: &*self.settings,
            destinations: &*self.destinations,
        };
        let analysis = analyse(document, &lookup, self.clock.now()).await?;
        let needs_password = match (&analysis.sealed_key, &q.password) {
            (Some(key), Some(password)) => {
                // Checked now so the wizard can say "contraseña incorrecta" before importing.
                self.cipher.open(key, password).await?;
                false
            }
            (Some(_), None) => true,
            (None, _) => false,
        };
        Ok(analysis.preview(needs_password))
    }
}
