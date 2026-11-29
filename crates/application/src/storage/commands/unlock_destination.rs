//! `UnlockDestination` / `LockDestination` (SDD §16.1.3): opening an encrypted copy (restore,
//! data explorer, a transfer, "Versiones en las copias") needs the identity of its
//! destination. Unlocking keeps it in memory for a while (and, if asked, remembers the
//! password in the keychain); locking forgets both.

use arka_domain::shared::DestinationId;
use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::crypto::Credential;
use crate::storage::support::{connected_store, load_destination};
use crate::support::parse_id;

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct UnlockDestination {
    pub destination_id: String,
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub password: Option<SecretString>,
    /// Instead of the password.
    #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
    pub recovery_key: Option<SecretString>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub remember: bool,
}

impl Command for UnlockDestination {
    type Output = ();
    const NAME: &'static str = "UnlockDestination";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id)?;
        if self.password.is_none() && self.recovery_key.is_none() {
            return Err(arka_domain::DomainError::InvalidValue {
                field: "password",
                reason: "the password or the recovery key is required".into(),
            }
            .into());
        }
        Ok(())
    }
}

pub struct UnlockDestinationHandler {
    ctx: StorageContext,
}

impl UnlockDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<UnlockDestination> for UnlockDestinationHandler {
    async fn handle(&self, cmd: UnlockDestination) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let destination = load_destination(&*self.ctx.destinations, id).await?;
        let store = connected_store(&self.ctx, &destination).await?;
        let credential = match (cmd.password, cmd.recovery_key) {
            (Some(password), _) => Credential::Password(password),
            (None, Some(key)) => Credential::RecoveryKey(key),
            (None, None) => return Err(AppError::Internal("validated".into())),
        };
        self.ctx
            .keys
            .unlock(&destination, &*store, &credential, cmd.remember)
            .await?;
        // Its incremental copies: a keychain without the deduplication key takes it back from
        // `key.age` (SDD §16.4). Best effort: a later write tries again.
        if let Err(e) = self.ctx.repositories.adopt_key(&destination).await {
            tracing::warn!(destination = %id, error = %e, "deduplication key not adopted");
        }
        // The copies that waited for it (an encrypted primary) can go now.
        self.ctx.sync.deliver_now(None);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct LockDestination {
    pub destination_id: String,
}

impl Command for LockDestination {
    type Output = ();
    const NAME: &'static str = "LockDestination";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct LockDestinationHandler {
    ctx: StorageContext,
}

impl LockDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<LockDestination> for LockDestinationHandler {
    async fn handle(&self, cmd: LockDestination) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        self.ctx.keys.forget(id);
        self.ctx
            .keys
            .remember(id, &SecretString::from(String::new()), false)
            .await
    }
}
