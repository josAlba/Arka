//! `DisableDestinationEncryption` (SDD §6.11): the next copies go in clear. The encrypted
//! copies stay as they are, and so do the keys in the destination (they open them).

use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::support::load_destination;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DisableDestinationEncryption {
    pub destination_id: String,
}

impl Command for DisableDestinationEncryption {
    type Output = ();
    const NAME: &'static str = "DisableDestinationEncryption";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id).map(drop)
    }
}

pub struct DisableDestinationEncryptionHandler {
    ctx: StorageContext,
}

impl DisableDestinationEncryptionHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<DisableDestinationEncryption> for DisableDestinationEncryptionHandler {
    async fn handle(&self, cmd: DisableDestinationEncryption) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        destination.disable_encryption(self.ctx.clock.now())?;
        self.ctx.destinations.save(&mut destination).await?;
        Ok(())
    }
}
