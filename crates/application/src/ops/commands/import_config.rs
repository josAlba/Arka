//! `ImportConfig` (SDD §9.5): imports a configuration file with the decisions of the user,
//! all or nothing. New ids, references re-mapped, imported tasks paused, secrets to the
//! keychain. The slow part (scrypt, images) runs before the transaction.

use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Command, CommandHandler, ErasedOutput, TransactionScope};
use crate::context::AppContext;
use crate::error::{AppError, ConfigProblem};
use crate::ops::OpsContext;
use crate::ops::config::import::{
    Decisions, Lookup, Writers, analyse, apply, knows, normalise_images,
};
use crate::ops::dto::{ImportActionDto, ImportDecisionInput, ImportResultDto};
use crate::ops::ports::{ActivityRecorder, ConfigCipher, ConfigCodec};
use crate::ports::{
    Clock, ImageNormalizer, ImageRepository, PlanRepository, SecretStore, ServerGroupRepository,
    ServerRepository, SettingsRepository,
};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ImportConfig {
    pub xml: String,
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub password: Option<SecretString>,
    /// One per conflict the user decided; the rest take `default_action`.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub decisions: Vec<ImportDecisionInput>,
    pub default_action: ImportActionDto,
}

impl Command for ImportConfig {
    type Output = ImportResultDto;
    const NAME: &'static str = "ImportConfig";
    /// scrypt and the images first; then one transaction of its own.
    const TRANSACTIONAL: bool = false;
}

pub struct ImportConfigHandler {
    servers: Arc<dyn ServerRepository>,
    groups: Arc<dyn ServerGroupRepository>,
    plans: Arc<dyn PlanRepository>,
    settings: Arc<dyn SettingsRepository>,
    destinations: Arc<dyn crate::storage::ports::DestinationRepository>,
    daily: Arc<dyn crate::daily::ports::DailyStore>,
    images: Arc<dyn ImageRepository>,
    normalizer: Arc<dyn ImageNormalizer>,
    secrets: Arc<dyn SecretStore>,
    codec: Arc<dyn ConfigCodec>,
    cipher: Arc<dyn ConfigCipher>,
    activity: Arc<dyn ActivityRecorder>,
    scope: Arc<dyn TransactionScope>,
    clock: Arc<dyn Clock>,
}

impl ImportConfigHandler {
    #[must_use]
    pub fn new(ctx: &AppContext, ops: &OpsContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            groups: ctx.server_groups.clone(),
            plans: ctx.plans.clone(),
            settings: ctx.settings.clone(),
            destinations: ops.destinations.clone(),
            daily: ops.daily.clone(),
            images: ctx.images.clone(),
            normalizer: ctx.image_normalizer.clone(),
            secrets: ctx.secrets.clone(),
            codec: ops.codec.clone(),
            cipher: ops.cipher.clone(),
            activity: ops.activity.clone(),
            scope: ops.scope.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ImportConfig> for ImportConfigHandler {
    async fn handle(&self, cmd: ImportConfig) -> Result<ImportResultDto, AppError> {
        let document = self.codec.decode(&cmd.xml)?;
        let now = self.clock.now();
        let lookup = Lookup {
            servers: &*self.servers,
            groups: &*self.groups,
            plans: &*self.plans,
            settings: &*self.settings,
            destinations: &*self.destinations,
        };
        let analysis = analyse(document, &lookup, now).await?;
        for decision in &cmd.decisions {
            if !knows(&analysis, &decision.key) {
                return Err(AppError::not_found("import item", &decision.key));
            }
        }
        let seal = match (&analysis.sealed_key, &cmd.password) {
            (Some(key), Some(password)) => Some(self.cipher.open(key, password).await?),
            (Some(_), None) if analysis.has_secrets() => {
                return Err(AppError::Config(ConfigProblem::PasswordRequired));
            }
            _ => None,
        };
        let images = normalise_images(analysis.images(), &*self.normalizer).await;
        let decisions = Decisions {
            by_key: cmd
                .decisions
                .iter()
                .map(|d| (d.key.clone(), d.action))
                .collect::<HashMap<_, _>>(),
            default: cmd.default_action,
        };
        let writers = Writers {
            servers: &*self.servers,
            groups: &*self.groups,
            plans: &*self.plans,
            settings: &*self.settings,
            destinations: &*self.destinations,
            daily: &*self.daily,
            images: &*self.images,
            secrets: &*self.secrets,
            activity: &*self.activity,
        };
        let out = self
            .scope
            .run(Box::pin(async {
                let result = apply(
                    &analysis,
                    &decisions,
                    seal.as_deref(),
                    images,
                    &writers,
                    now,
                )
                .await?;
                Ok(Box::new(result) as ErasedOutput)
            }))
            .await?;
        out.downcast::<ImportResultDto>()
            .map(|r| *r)
            .map_err(|_| AppError::Internal("unexpected import result".into()))
    }
}
