//! `CancelDestinationTransfer` (SDD §6.11.2): a running transfer stops at the next version
//! (the runtime records it as cancelled); a queued or paused one is cancelled now. What was
//! copied stays recorded in the new destination and the source is untouched.

use arka_domain::shared::TransferId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::support::load_transfer;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CancelDestinationTransfer {
    pub transfer_id: String,
}

impl Command for CancelDestinationTransfer {
    type Output = ();
    const NAME: &'static str = "CancelDestinationTransfer";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<TransferId>(&self.transfer_id).map(drop)
    }
}

pub struct CancelDestinationTransferHandler {
    ctx: StorageContext,
}

impl CancelDestinationTransferHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<CancelDestinationTransfer> for CancelDestinationTransferHandler {
    async fn handle(&self, cmd: CancelDestinationTransfer) -> Result<(), AppError> {
        let id: TransferId = parse_id(&cmd.transfer_id)?;
        if self.ctx.transfer_runtime.cancel(id) {
            return Ok(());
        }
        let mut transfer = load_transfer(&self.ctx, id).await?;
        transfer.cancel(self.ctx.clock.now())?;
        self.ctx.transfers.save(&mut transfer).await?;
        Ok(())
    }
}
