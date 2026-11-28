//! Storage context (SDD §6.11, §10.6, ADR-011): the destinations where versions are kept,
//! the copies of each version in them, the copy synchronizer and the volumes of this
//! computer. Encryption (`age`) plugs into [`ports::CopyEncryptor`] in wave 2B-crypt.

pub mod commands;
mod context;
pub mod dto;
pub mod ports;
pub mod queries;
pub(crate) mod support;
pub mod sync;
pub mod transfer;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod transfer_tests;

use std::sync::Arc;

use arka_domain::storage::StorageEvent;

pub use context::StorageContext;
pub use support::{QuotaOutcome, RetentionOutcome};
pub use sync::{CopySynchronizer, DeliveryProgressSink, NoProgress, SyncReport};
pub use transfer::{DestinationTransferService, NoTransferProgress, TransferProgressSink};

use self::commands::{
    AddDestination, AddDestinationHandler, CancelDestinationTransfer,
    CancelDestinationTransferHandler, ChangePlanTargets, ChangePlanTargetsHandler,
    DeliverPendingCopies, DeliverPendingCopiesHandler, EjectDestination, EjectDestinationHandler,
    EjectVolume, EjectVolumeHandler, MoveDestinationRoot, MoveDestinationRootHandler,
    ObserveDestination, ObserveDestinationHandler, RemoveDestination, RemoveDestinationHandler,
    ResumeDestinationTransfer, ResumeDestinationTransferHandler, SetDestinationQuota,
    SetDestinationQuotaHandler, TestDestination, TestDestinationHandler, TransferDestination,
    TransferDestinationHandler, TrustDestinationHostKey, TrustDestinationHostKeyHandler,
    UpdateDestination, UpdateDestinationHandler,
};
use self::queries::{
    BrowseDestination, BrowseDestinationHandler, DetectVolumes, DetectVolumesHandler,
    GetDestinationDetail, GetDestinationDetailHandler, GetDestinationTransfer,
    GetDestinationTransferHandler, ListDestinationTransfers, ListDestinationTransfersHandler,
    ListDestinations, ListDestinationsHandler, LocateVolume, LocateVolumeHandler,
    PreviewDestinationQuota, PreviewDestinationQuotaHandler, PreviewDestinationTransfer,
    PreviewDestinationTransferHandler,
};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::ports::SettingsRepository;

/// Registers the commands of the Storage context.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &StorageContext,
    settings: Arc<dyn SettingsRepository>,
) -> CommandBusBuilder {
    builder
        .handler::<AddDestination>(Arc::new(AddDestinationHandler::new(ctx)))
        .handler::<UpdateDestination>(Arc::new(UpdateDestinationHandler::new(ctx)))
        .handler::<RemoveDestination>(Arc::new(RemoveDestinationHandler::new(ctx)))
        .handler::<TestDestination>(Arc::new(TestDestinationHandler::new(ctx)))
        .handler::<TrustDestinationHostKey>(Arc::new(TrustDestinationHostKeyHandler::new(ctx)))
        .handler::<MoveDestinationRoot>(Arc::new(MoveDestinationRootHandler::new(ctx)))
        .handler::<EjectDestination>(Arc::new(EjectDestinationHandler::new(ctx)))
        .handler::<EjectVolume>(Arc::new(EjectVolumeHandler::new(ctx)))
        .handler::<DeliverPendingCopies>(Arc::new(DeliverPendingCopiesHandler::new(ctx)))
        .handler::<ObserveDestination>(Arc::new(ObserveDestinationHandler::new(ctx)))
        .handler::<ChangePlanTargets>(Arc::new(ChangePlanTargetsHandler::new(ctx, settings)))
        .handler::<TransferDestination>(Arc::new(TransferDestinationHandler::new(ctx)))
        .handler::<ResumeDestinationTransfer>(Arc::new(ResumeDestinationTransferHandler::new(ctx)))
        .handler::<CancelDestinationTransfer>(Arc::new(CancelDestinationTransferHandler::new(ctx)))
        .handler::<SetDestinationQuota>(Arc::new(SetDestinationQuotaHandler::new(ctx)))
}

/// Replaces the catalog handlers that touch files with their multi-destination versions
/// (`DeleteVersion`, `VerifyVersion`). Call it after `commands::register_all` and the ops.
#[must_use]
pub fn register_catalog_overrides(
    builder: CommandBusBuilder,
    app: &crate::context::AppContext,
    ops: &crate::ops::OpsContext,
    ctx: &StorageContext,
) -> CommandBusBuilder {
    use crate::commands::{DeleteVersion, DeleteVersionHandler};
    use crate::ops::commands::{VerifyVersion, VerifyVersionHandler};
    builder
        .handler::<DeleteVersion>(Arc::new(
            DeleteVersionHandler::new(app).with_storage(ctx.clone()),
        ))
        .handler::<VerifyVersion>(Arc::new(
            VerifyVersionHandler::new(app, ops).with_storage(ctx.clone()),
        ))
}

/// Registers the queries of the Storage context.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, ctx: &StorageContext) -> QueryBusBuilder {
    builder
        .handler::<LocateVolume>(Arc::new(LocateVolumeHandler::new(ctx)))
        .handler::<ListDestinations>(Arc::new(ListDestinationsHandler::new(ctx)))
        .handler::<GetDestinationDetail>(Arc::new(GetDestinationDetailHandler::new(ctx)))
        .handler::<DetectVolumes>(Arc::new(DetectVolumesHandler::new(ctx)))
        .handler::<BrowseDestination>(Arc::new(BrowseDestinationHandler::new(ctx)))
        .handler::<PreviewDestinationTransfer>(Arc::new(PreviewDestinationTransferHandler::new(
            ctx,
        )))
        .handler::<GetDestinationTransfer>(Arc::new(GetDestinationTransferHandler::new(ctx)))
        .handler::<ListDestinationTransfers>(Arc::new(ListDestinationTransfersHandler::new(ctx)))
        .handler::<PreviewDestinationQuota>(Arc::new(PreviewDestinationQuotaHandler::new(ctx)))
}

/// `GetSchematic` with the fourth column. Call it after `queries::register_all`.
#[must_use]
pub fn register_query_overrides(
    builder: QueryBusBuilder,
    app: &crate::context::AppContext,
    ctx: &StorageContext,
) -> QueryBusBuilder {
    use crate::queries::{GetSchematic, GetSchematicHandler};
    builder.handler::<GetSchematic>(Arc::new(
        GetSchematicHandler::new(app).with_storage(ctx.clone()),
    ))
}

/// React-query keys to refetch after a storage event (`['destinations']`, the schematic and
/// the registry of copies).
#[must_use]
pub fn invalidated_keys(event: &StorageEvent) -> Vec<Vec<String>> {
    let key = |k: &str| vec![k.to_owned()];
    let destination = vec!["destination".to_owned(), event.destination_id().to_string()];
    match event {
        StorageEvent::DestinationAdded { .. }
        | StorageEvent::DestinationUpdated { .. }
        | StorageEvent::DestinationRemoved { .. }
        | StorageEvent::DestinationConnected { .. }
        | StorageEvent::DestinationDisconnected { .. }
        | StorageEvent::DestinationError { .. }
        | StorageEvent::DestinationQuotaChanged { .. }
        | StorageEvent::DestinationQuotaExceeded { .. }
        | StorageEvent::DestinationQuotaRestored { .. } => vec![
            key("destinations"),
            destination,
            key("schematic"),
            key("activity"),
            key("space"),
        ],
        StorageEvent::DestinationTransferStarted { to, .. }
        | StorageEvent::DestinationTransferCompleted { to, .. }
        | StorageEvent::DestinationTransferFailed { to, .. }
        | StorageEvent::DestinationTransferCancelled { to, .. } => vec![
            key("destinations"),
            destination,
            vec!["destination".to_owned(), to.to_string()],
            key("transfers"),
            key("schematic"),
            key("plans"),
            key("versions"),
            key("activity"),
        ],
        StorageEvent::VersionCopyStored { plan_id, .. }
        | StorageEvent::VersionCopyPending { plan_id, .. }
        | StorageEvent::VersionCopyFailed { plan_id, .. }
        | StorageEvent::VersionCopyDeleted { plan_id, .. } => vec![
            key("destinations"),
            destination,
            key("schematic"),
            key("versions"),
            vec!["plan".to_owned(), plan_id.to_string()],
            key("activity"),
        ],
    }
}
