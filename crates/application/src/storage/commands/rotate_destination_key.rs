//! `RotateDestinationKey` (SDD §16.1.4): a new key encrypts the next copies (the current one
//! may be compromised); the older copies keep theirs, which stay in the identity sealed with
//! the password. The recovery key is renewed too (a new recovery sheet).

use arka_domain::shared::DestinationId;
use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::crypto::Credential;
use crate::storage::support::{connected_store, load_destination, write_keys};
use crate::support::parse_id;

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RotateDestinationKey {
    pub destination_id: String,
    #[cfg_attr(feature = "ipc", specta(type = String))]
    pub password: SecretString,
    /// The new recovery key (`PrepareDestinationEncryption`).
    #[cfg_attr(feature = "ipc", specta(type = String))]
    pub recovery_key: SecretString,
}

impl Command for RotateDestinationKey {
    type Output = ();
    const NAME: &'static str = "RotateDestinationKey";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct RotateDestinationKeyHandler {
    ctx: StorageContext,
}

impl RotateDestinationKeyHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<RotateDestinationKey> for RotateDestinationKeyHandler {
    async fn handle(&self, cmd: RotateDestinationKey) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        if destination.encryption().is_none() {
            return Err(arka_domain::DomainError::EncryptionState("not encrypted").into());
        }
        let encryptor = self.ctx.keys.encryptor().clone();
        let recovery = encryptor.normalize_recovery_key(&cmd.recovery_key)?;
        let store = connected_store(&self.ctx, &destination).await?;
        let current = self
            .ctx
            .keys
            .open(&*store, &Credential::Password(cmd.password.clone()))
            .await?;
        let new = encryptor.new_key().await?;
        let identity = encryptor.combine(&new.identity, &current);
        write_keys(
            &self.ctx,
            &destination,
            &*store,
            &identity,
            &cmd.password,
            Some(&recovery),
        )
        .await?;
        destination.rotate_key(new.recipient, new.key, self.ctx.clock.now())?;
        self.ctx.destinations.save(&mut destination).await?;
        self.ctx.keys.keep(id, identity).await;
        Ok(())
    }
}
