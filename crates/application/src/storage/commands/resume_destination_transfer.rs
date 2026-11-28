//! `ResumeDestinationTransfer` ("Reanudar", SDD §6.11.2): a transfer paused by a transient
//! failure goes back to the queue and continues where it stopped (what is already verified
//! in the new destination is skipped).

use arka_domain::shared::TransferId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::support::{ensure_transfer_free, load_transfer};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ResumeDestinationTransfer {
    pub transfer_id: String,
}

impl Command for ResumeDestinationTransfer {
    type Output = ();
    const NAME: &'static str = "ResumeDestinationTransfer";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<TransferId>(&self.transfer_id).map(drop)
    }
}

pub struct ResumeDestinationTransferHandler {
    ctx: StorageContext,
}

impl ResumeDestinationTransferHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<ResumeDestinationTransfer> for ResumeDestinationTransferHandler {
    async fn handle(&self, cmd: ResumeDestinationTransfer) -> Result<(), AppError> {
        let mut transfer = load_transfer(&self.ctx, parse_id(&cmd.transfer_id)?).await?;
        ensure_transfer_free(
            &self.ctx,
            &[transfer.from(), transfer.to()],
            Some(transfer.id()),
        )
        .await?;
        transfer.resume(self.ctx.clock.now())?;
        self.ctx.transfers.save(&mut transfer).await?;
        self.ctx.transfer_runtime.submit(transfer.id());
        Ok(())
    }
}
