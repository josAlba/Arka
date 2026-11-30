//! `EnableDestinationEncryption` (RF-38, SDD §16.1): the destination encrypts its next copies
//! with `age`. A new X25519 key is generated, sealed with the password and with the recovery
//! key (`PrepareDestinationEncryption` gave it to the user first) and written into the
//! destination; only the public key is kept in `arka.db`. A destination that already holds
//! keys of Arka (encryption turned off before) keeps them: they are opened with its password
//! and travel with the new key, so the old copies can still be opened.

use arka_domain::shared::DestinationId;
use arka_domain::storage::check_password;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::crypto::{Credential, IDENTITY_FILE};
use crate::storage::support::{connected_store, load_destination, write_keys};
use crate::support::parse_id;

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct EnableDestinationEncryption {
    pub destination_id: String,
    /// Typed twice in the wizard; at least 12 characters and a strength of 3.
    #[cfg_attr(feature = "ipc", specta(type = String))]
    pub password: SecretString,
    /// The 24 words shown in the recovery sheet.
    #[cfg_attr(feature = "ipc", specta(type = String))]
    pub recovery_key: SecretString,
    /// "Recordar en el llavero" (off by default).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub remember: bool,
    /// The password of the keys the destination already holds (a re-activation), when it
    /// is not the new one.
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub previous_password: Option<SecretString>,
}

impl Command for EnableDestinationEncryption {
    type Output = ();
    const NAME: &'static str = "EnableDestinationEncryption";
    /// Writes into the destination (scrypt takes about a second): no database transaction.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id)?;
        check_password(self.password.expose_secret())?;
        Ok(())
    }
}

pub struct EnableDestinationEncryptionHandler {
    ctx: StorageContext,
}

impl EnableDestinationEncryptionHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<EnableDestinationEncryption> for EnableDestinationEncryptionHandler {
    async fn handle(&self, cmd: EnableDestinationEncryption) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        if destination.encryption().is_some() {
            return Err(arka_domain::DomainError::EncryptionState("already encrypted").into());
        }
        let encryptor = self.ctx.keys.encryptor().clone();
        let recovery = encryptor.normalize_recovery_key(&cmd.recovery_key)?;
        let store = connected_store(&self.ctx, &destination).await?;
        // Keys left by an earlier activation: they must keep opening the old copies.
        let previous = match store.read_meta(IDENTITY_FILE).await? {
            Some(_) => {
                let password = cmd
                    .previous_password
                    .clone()
                    .unwrap_or_else(|| cmd.password.clone());
                Some(
                    self.ctx
                        .keys
                        .open(&*store, &Credential::Password(password))
                        .await?,
                )
            }
            None => None,
        };
        let new = encryptor.new_key().await?;
        let identity = match &previous {
            Some(old) => encryptor.combine(&new.identity, old),
            None => new.identity.clone(),
        };
        write_keys(
            &self.ctx,
            &destination,
            &*store,
            &identity,
            &cmd.password,
            Some(&recovery),
        )
        .await?;
        let older = match &previous {
            Some(old) => encryptor.keys_of(old)?,
            None => Vec::new(),
        };
        destination.enable_encryption(new.recipient, new.key, older, self.ctx.clock.now())?;
        self.ctx.destinations.save(&mut destination).await?;
        self.ctx.keys.keep(id, identity).await;
        self.ctx
            .keys
            .remember(id, &cmd.password, cmd.remember)
            .await?;
        tracing::info!(destination = %id, "destination encryption enabled");
        Ok(())
    }
}
