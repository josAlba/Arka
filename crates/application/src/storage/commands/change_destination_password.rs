//! `ChangeDestinationPassword` (SDD §16.1.4, §16.1.10): seals the identity of the
//! destination again with a new password; the versions are not touched. The current password
//! opens it, or the recovery key when the password was forgotten.

use arka_domain::shared::DestinationId;
use arka_domain::storage::check_password;
use async_trait::async_trait;
use secrecy::{ExposeSecret, SecretString};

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
pub struct ChangeDestinationPassword {
    pub destination_id: String,
    /// The current password, or `None` with the recovery key.
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub current_password: Option<SecretString>,
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub recovery_key: Option<SecretString>,
    #[cfg_attr(feature = "ipc", specta(type = String))]
    pub new_password: SecretString,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub remember: bool,
}

impl Command for ChangeDestinationPassword {
    type Output = ();
    const NAME: &'static str = "ChangeDestinationPassword";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id)?;
        check_password(self.new_password.expose_secret())?;
        if self.current_password.is_none() && self.recovery_key.is_none() {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "current_password",
                reason: "the current password or the recovery key is required".into(),
            }
            .into());
        }
        Ok(())
    }
}

pub struct ChangeDestinationPasswordHandler {
    ctx: StorageContext,
}

impl ChangeDestinationPasswordHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<ChangeDestinationPassword> for ChangeDestinationPasswordHandler {
    async fn handle(&self, cmd: ChangeDestinationPassword) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        if destination.encryption().is_none() {
            return Err(arka_domain::DomainError::EncryptionState("not encrypted").into());
        }
        let store = connected_store(&self.ctx, &destination).await?;
        let credential = match (&cmd.current_password, &cmd.recovery_key) {
            (Some(password), _) => Credential::Password(password.clone()),
            (None, Some(key)) => Credential::RecoveryKey(key.clone()),
            (None, None) => return Err(AppError::Internal("validated".into())),
        };
        let identity = self.ctx.keys.open(&*store, &credential).await?;
        // Only the copy sealed with the password changes; the recovery key stays valid.
        write_keys(
            &self.ctx,
            &destination,
            &*store,
            &identity,
            &cmd.new_password,
            None,
        )
        .await?;
        destination.password_changed(credential.is_recovery_key(), self.ctx.clock.now())?;
        self.ctx.destinations.save(&mut destination).await?;
        self.ctx.keys.keep(id, identity).await;
        self.ctx
            .keys
            .remember(id, &cmd.new_password, cmd.remember)
            .await?;
        Ok(())
    }
}
