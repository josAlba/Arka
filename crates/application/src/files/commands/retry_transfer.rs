//! `RetryTransfer`: queues a failed or cancelled job again; it resumes where it stopped.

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
pub struct RetryTransfer {
    pub transfer_id: String,
}

impl Command for RetryTransfer {
    type Output = ();
    const NAME: &'static str = "RetryTransfer";
    const TRANSACTIONAL: bool = false;
}

pub struct RetryTransferHandler {
    transfers: Arc<dyn TransferQueue>,
}

impl RetryTransferHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self {
            transfers: ctx.transfers.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<RetryTransfer> for RetryTransferHandler {
    async fn handle(&self, cmd: RetryTransfer) -> Result<(), AppError> {
        self.transfers.retry(&cmd.transfer_id)
    }
}
