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
    /// The user confirmed that encrypted copies are stored **in clear** in the new
    /// destination (it does not encrypt, SDD §6.11.2).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub allow_decrypt: bool,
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
    /// Serialises "is there another transfer between these destinations?" + "save and
    /// queue it": the command is not transactional, so two requests could both pass the
    /// check and run two transfers over the same destinations.
    queueing: futures::lock::Mutex<()>,
}

impl TransferDestinationHandler {
    #[must_use]
    pub fn new(ctx: &StorageContext) -> Self {
        Self {
            ctx: ctx.clone(),
            queueing: futures::lock::Mutex::new(()),
        }
    }
}

#[async_trait]
impl CommandHandler<TransferDestination> for TransferDestinationHandler {
    async fn handle(&self, cmd: TransferDestination) -> Result<String, AppError> {
        let _queueing = self.queueing.lock().await;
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
        let scope = scope_of(cmd.plan_ids.as_deref())?;
        let sealing = sealed_in_scope(&self.ctx, &from, &to, &scope).await?;
        if sealing.decrypts && !cmd.allow_decrypt {
            return Err(AppError::Crypto(
                crate::error::CryptoProblem::DecryptNotConfirmed,
            ));
        }
        if sealing.needs_identity {
            let store = self.ctx.stores.store(&from).await?;
            self.ctx.keys.require(&from, &*store).await?;
        }
        let mut transfer = DestinationTransfer::start(
            TransferId::new(),
            (from.id(), from.name().clone()),
            (to.id(), to.name().clone()),
            cmd.mode.into(),
            scope,
            cmd.retarget_plans,
            cmd.remove_source,
            self.ctx.clock.now(),
        )?;
        self.ctx.transfers.save(&mut transfer).await?;
        self.ctx.transfer_runtime.submit(transfer.id());
        Ok(transfer.id().to_string())
    }
}

/// What the encryption asks of a transfer (SDD §6.11.2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Sealing {
    /// Some copies of the scope are encrypted and the new destination keeps them in clear.
    pub decrypts: bool,
    /// Some encrypted copies must be decrypted (another key, or in clear): the source must
    /// be unlocked.
    pub needs_identity: bool,
}

/// Looks at the copies of `from` in the scope.
pub(crate) async fn sealed_in_scope(
    ctx: &StorageContext,
    from: &arka_domain::storage::Destination,
    to: &arka_domain::storage::Destination,
    scope: &TransferScope,
) -> Result<Sealing, AppError> {
    let target_key = to.encryption().map(|e| e.key.clone());
    let mut out = Sealing::default();
    for plan in ctx.plans.list().await? {
        if !scope.includes(plan.id()) {
            continue;
        }
        for v in ctx.versions.list_by_plan(plan.id()).await? {
            if v.status().is_deleted() {
                continue;
            }
            let Some(copy) = v.copy(from.id()).filter(|c| c.state().is_available()) else {
                continue;
            };
            if let Some(key) = copy.key() {
                // A deduplicated copy is always read chunk by chunk (decrypted), whatever
                // the key of the new destination.
                if target_key.as_ref() != Some(key) || v.format().is_dedup() {
                    out.needs_identity = true;
                }
                if target_key.is_none() {
                    out.decrypts = true;
                }
            }
        }
    }
    Ok(out)
}
