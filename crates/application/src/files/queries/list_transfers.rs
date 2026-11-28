//! `ListTransfers`: the jobs of the queue (the panel; afterwards `files://transfers`).

use std::sync::Arc;

use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::files::FilesContext;
use crate::files::dto::FsTransferDto;
use crate::files::ports::TransferQueue;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type)
)]
pub struct ListTransfers;

impl Query for ListTransfers {
    type Output = Vec<FsTransferDto>;
    const NAME: &'static str = "ListTransfers";
}

pub struct ListTransfersHandler {
    transfers: Arc<dyn TransferQueue>,
}

impl ListTransfersHandler {
    #[must_use]
    pub fn new(ctx: &FilesContext) -> Self {
        Self {
            transfers: ctx.transfers.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListTransfers> for ListTransfersHandler {
    async fn handle(&self, _q: ListTransfers) -> Result<Vec<FsTransferDto>, AppError> {
        Ok(self.transfers.list())
    }
}
