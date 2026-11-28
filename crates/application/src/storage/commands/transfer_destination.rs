//! `TransferDestination` (SDD §6.11.2, RF-63): queues the transfer of the copies of a
//! destination to another one. Both must be connected, different places, and free of other
//! transfers; the runtime runs it in the background.

use arka_domain::shared::{DestinationId, PlanId, TransferId};
use arka_domain::storage::{DestinationTransfer, TransferScope};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::error::AppError;
use crate::storage::StorageContext;
use crate::storage::dto::TransferModeDto;
use crate::storage::support::{
    ensure_connected, ensure_transfer_free, load_destination, same_location,
};
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TransferDestination {
    pub from_id: String,
    pub to_id: String,
    pub mode: TransferModeDto,
    /// `None`: every plan.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub plan_ids: Option<Vec<String>>,
    /// The plans switch to the new destination (same role and retention).
    pub retarget_plans: bool,
    /// Remove the source destination at the end (only when moving, and if nobody uses it).
    pub remove_source: bool,
}

impl Command for TransferDestination {
    type Output = String;
    const NAME: &'static str = "TransferDestination";
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<DestinationId>(&self.from_id)?;
        parse_id::<DestinationId>(&self.to_id)?;
        scope_of(self.plan_ids.as_deref()).map(drop)
    }
}

pub(crate) fn scope_of(plans: Option<&[String]>) -> Result<TransferScope, AppError> {
    match plans {
        None => Ok(TransferScope::All),
        Some(ids) => {
            let ids = ids
                .iter()
                .map(|id| parse_id::<PlanId>(id))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(TransferScope::plans(ids)?)
        }
    }
}

pub struct TransferDestinationHandler {
    ctx: StorageContext,
}

impl TransferDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<TransferDestination> for TransferDestinationHandler {
    async fn handle(&self, cmd: TransferDestination) -> Result<String, AppError> {
        let from = load_destination(&*self.ctx.destinations, parse_id(&cmd.from_id)?).await?;
        let to = load_destination(&*self.ctx.destinations, parse_id(&cmd.to_id)?).await?;
        if same_location(&from, &to) {
            return Err(arka_domain::DomainError::InvalidTransfer(
                "the new destination is the same place as the source",
            )
            .into());
        }
        ensure_transfer_free(&self.ctx, &[from.id(), to.id()], None).await?;
        ensure_connected(&self.ctx, &from).await?;
        ensure_connected(&self.ctx, &to).await?;
        let mut transfer = DestinationTransfer::start(
            TransferId::new(),
            (from.id(), from.name().clone()),
            (to.id(), to.name().clone()),
            cmd.mode.into(),
            scope_of(cmd.plan_ids.as_deref())?,
            cmd.retarget_plans,
            cmd.remove_source,
            self.ctx.clock.now(),
        )?;
        self.ctx.transfers.save(&mut transfer).await?;
        self.ctx.transfer_runtime.submit(transfer.id());
        Ok(transfer.id().to_string())
    }
}
