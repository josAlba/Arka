//! `ClearTransfers`: forgets the finished jobs of the queue ("Limpiar").

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::ports::TransferQueue;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct ClearTransfers;

impl Command for ClearTransfers {
    type Output = ();
    const NAME: &'static str = "ClearTransfers";
    const TRANSACTIONAL: bool = false;
}

pub struct ClearTransfersHandler {
    transfers: Arc<dyn TransferQueue>,
}

impl ClearTransfersHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self {
            transfers: ctx.transfers.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<ClearTransfers> for ClearTransfersHandler {
    async fn handle(&self, _cmd: ClearTransfers) -> Result<(), AppError> {
        self.transfers.clear_finished();
        Ok(())
    }
}
