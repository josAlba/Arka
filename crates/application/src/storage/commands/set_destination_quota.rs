//! `SetDestinationQuota` (SDD §6.11.3, RF-64): the maximum space Arka may use in a
//! destination (`None` removes it). With `freeOldest` a lower limit is applied now through
//! the synchronizer (when the destination is connected; otherwise when it comes back).

use arka_domain::shared::DestinationId;
use arka_domain::storage::QuotaPolicy;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::DestinationQuotaDto;
use crate::storage::support::{load_destination, observe_quota};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetDestinationQuota {
    pub destination_id: String,
    /// `None`: no maximum (the limit is the free space of the disk).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub quota: Option<DestinationQuotaDto>,
}

impl Command for SetDestinationQuota {
    type Output = ();
    const NAME: &'static str = "SetDestinationQuota";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.destination_id)?;
        if let Some(q) = &self.quota {
            q.parse()?;
        }
        Ok(())
    }
}

pub struct SetDestinationQuotaHandler {
    ctx: StorageContext,
}

impl SetDestinationQuotaHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<SetDestinationQuota> for SetDestinationQuotaHandler {
    async fn handle(&self, cmd: SetDestinationQuota) -> Result<(), AppError> {
        let id: DestinationId = parse_id(&cmd.destination_id)?;
        let mut destination = load_destination(&*self.ctx.destinations, id).await?;
        let quota = cmd
            .quota
            .as_ref()
            .map(DestinationQuotaDto::parse)
            .transpose()?;
        if !destination.set_quota(quota, self.ctx.clock.now())? {
            return Ok(());
        }
        self.ctx.destinations.save(&mut destination).await?;
        // Over or under the new maximum (`DestinationQuotaExceeded` / `…Restored`).
        observe_quota(&self.ctx, id, None, false).await;
        if quota.is_some_and(|q| q.when_full() == QuotaPolicy::FreeOldest) {
            self.ctx.sync.deliver_now(Some(id));
        }
        Ok(())
    }
}
