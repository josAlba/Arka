//! `DeliverPendingCopies` ("Entregar ahora", SDD §10.6): pokes the synchronizer.

use arka_domain::shared::DestinationId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::DeliveryRequestDto;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DeliverPendingCopies {
    /// `None`: every destination.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub destination_id: Option<String>,
}

impl Command for DeliverPendingCopies {
    type Output = DeliveryRequestDto;
    const NAME: &'static str = "DeliverPendingCopies";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        self.destination_id
            .as_deref()
            .map(parse_id::<DestinationId>)
            .transpose()
            .map(drop)
    }
}

pub struct DeliverPendingCopiesHandler {
    ctx: StorageContext,
}

impl DeliverPendingCopiesHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<DeliverPendingCopies> for DeliverPendingCopiesHandler {
    async fn handle(&self, cmd: DeliverPendingCopies) -> Result<DeliveryRequestDto, AppError> {
        let only: Option<DestinationId> =
            cmd.destination_id.as_deref().map(parse_id).transpose()?;
        let rows = self.ctx.reader.list().await?;
        let mut report = DeliveryRequestDto {
            pending: 0,
            disconnected: 0,
        };
        for row in rows
            .iter()
            .filter(|r| only.is_none_or(|id| r.destination.id() == id))
            .filter(|r| r.pending > 0)
        {
            report.pending += row.pending;
            if !row.destination.status().is_connected() {
                report.disconnected += 1;
            }
        }
        self.ctx.sync.deliver_now(only);
        Ok(report)
    }
}
