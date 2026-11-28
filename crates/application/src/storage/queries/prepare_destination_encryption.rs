//! `PrepareDestinationEncryption` (SDD §16.1.10): a new recovery key (24 words) for the
//! recovery sheet the wizard shows **before** encryption is turned on (or the key rotated).
//! It writes nothing: the command that follows gets the same words back.

use async_trait::async_trait;
use secrecy::ExposeSecret;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::RecoveryKeyDto;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct PrepareDestinationEncryption;

impl Query for PrepareDestinationEncryption {
    type Output = RecoveryKeyDto;
    const NAME: &'static str = "PrepareDestinationEncryption";
}

pub struct PrepareDestinationEncryptionHandler {
    ctx: StorageContext,
}

impl PrepareDestinationEncryptionHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<PrepareDestinationEncryption> for PrepareDestinationEncryptionHandler {
    async fn handle(&self, _: PrepareDestinationEncryption) -> Result<RecoveryKeyDto, AppError> {
        let key = self.ctx.keys.encryptor().recovery_key();
        let words = key
            .expose_secret()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        Ok(RecoveryKeyDto {
            words,
            min_password_chars: u32::try_from(arka_domain::storage::MIN_PASSWORD_CHARS)
                .unwrap_or(12),
            min_password_strength: arka_domain::storage::MIN_PASSWORD_STRENGTH,
        })
    }
}
