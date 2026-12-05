//! `RemoveDestination`: only when no plan uses it (change the destinations of those plans
//! first). Its versions stay where they are; the registry keeps their history.

use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::support::{load_destination, location_secrets};
use crate::support::{forget_secrets, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RemoveDestination {
    pub destination_id: String,
}

impl Command for RemoveDestination {
    type Output = ();
    const NAME: &'static str = "RemoveDestination";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct RemoveDestinationHandler {
    ctx: StorageContext,
}

impl RemoveDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<RemoveDestination> for RemoveDestinationHandler {
    async fn handle(&self, cmd: RemoveDestination) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        let used = self
            .ctx
            .plans
            .list()
            .await?
            .iter()
            .filter(|p| !p.is_deleted() && p.targets().contains(id))
            .count();
        destination.remove(used, self.ctx.clock.now())?;
        self.ctx.destinations.save(&mut destination).await?;
        // Its credentials and, if it encrypted, the remembered password and the MAC key.
        let mut secrets = location_secrets(destination.location());
        secrets.extend(crate::storage::crypto::remembered_ref(id).ok());
        secrets.extend(crate::storage::crypto::mac_key_ref(id).ok());
        forget_secrets(&*self.ctx.secrets, &secrets).await;
        self.ctx.keys.forget_remembered(id);
        self.ctx.stores.forget(id);
        Ok(())
    }
}
