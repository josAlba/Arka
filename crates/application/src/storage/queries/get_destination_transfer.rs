//! `GetDestinationTransfer` and `ListDestinationTransfers` (SDD §6.11.2): a transfer and
//! the recent ones (the dock and the panel of a destination).

use arka_domain::shared::TransferId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::DestinationTransferDto;
use crate::storage::support::load_transfer;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GetDestinationTransfer {
    pub transfer_id: String,
}

impl Query for GetDestinationTransfer {
    type Output = DestinationTransferDto;
    const NAME: &'static str = "GetDestinationTransfer";
}

pub struct GetDestinationTransferHandler {
    ctx: StorageContext,
}

impl GetDestinationTransferHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl QueryHandler<GetDestinationTransfer> for GetDestinationTransferHandler {
    async fn handle(&self, q: GetDestinationTransfer) -> Result<DestinationTransferDto, AppError> {
        let id: TransferId = parse_id(&q.transfer_id)?;
        Ok(DestinationTransferDto::of(
            &load_transfer(&self.ctx, id).await?,
        ))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListDestinationTransfers {
    /// Only the queued, running or paused ones (resumable failures).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub open_only: bool,
}

impl Query for ListDestinationTransfers {
    type Output = Vec<DestinationTransferDto>;
    const NAME: &'static str = "ListDestinationTransfers";
}

pub struct ListDestinationTransfersHandler {
    ctx: StorageContext,
}

impl ListDestinationTransfersHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

/// How many transfers the list keeps.
const RECENT: u32 = 20;

#[async_trait]
impl QueryHandler<ListDestinationTransfers> for ListDestinationTransfersHandler {
    async fn handle(
        &self,
        q: ListDestinationTransfers,
    ) -> Result<Vec<DestinationTransferDto>, AppError> {
        use arka_domain::storage::TransferState;
        Ok(self
            .ctx
            .transfers
            .recent(RECENT)
            .await?
            .iter()
            .filter(|t| {
                !q.open_only
                    || t.state().is_active()
                    || matches!(
                        t.state(),
                        TransferState::Failed {
                            resumable: true,
                            ..
                        }
                    )
            })
            .map(DestinationTransferDto::of)
            .collect())
    }
}
