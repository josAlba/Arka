//! `CancelTransfer`: stops a queued or running job (what it already wrote stays; a file in
//! the middle of being written is discarded). Whether it was cancelled.

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::ports::TransferQueue;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CancelTransfer {
    pub transfer_id: String,
}

impl Command for CancelTransfer {
    type Output = bool;
    const NAME: &'static str = "CancelTransfer";
    const TRANSACTIONAL: bool = false;
}

pub struct CancelTransferHandler {
    transfers: Arc<dyn TransferQueue>,
}

impl CancelTransferHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self {
            transfers: ctx.transfers.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<CancelTransfer> for CancelTransferHandler {
    async fn handle(&self, cmd: CancelTransfer) -> Result<bool, AppError> {
        Ok(self.transfers.cancel(&cmd.transfer_id))
    }
}
