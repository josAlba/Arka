//! Storage context (SDD §6.11, §10.6, ADR-011): the destinations where versions are kept,
//! the copies of each version in them, the copy synchronizer and the volumes of this
//! computer, and the encryption of the copies with `age` ([`crypto`]).

pub mod commands;
pub mod compaction;
mod context;
pub mod crypto;
pub mod dedup;
pub mod dto;
pub mod objects;
pub mod ports;
pub mod queries;
pub mod snapshot;
pub mod speed;
pub(crate) mod support;
pub mod sync;
pub mod transfer;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod crypto_tests;
#[cfg(test)]
mod integrity_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod transfer_tests;

use std::sync::Arc;

use arka_domain::storage::StorageEvent;

pub use compaction::RepositoryCompactor;
pub use context::StorageContext;
pub use support::{QuotaOutcome, RetentionOutcome};
pub use sync::{CopySynchronizer, DeliveryProgressSink, NoProgress, SyncReport};
pub use transfer::{DestinationTransferService, NoTransferProgress, TransferProgressSink};

use self::commands::{
    AddDestination, AddDestinationHandler, CancelDestinationTransfer,
    CancelDestinationTransferHandler, ChangeDestinationPassword, ChangeDestinationPasswordHandler,
    ChangePlanTargets, ChangePlanTargetsHandler, CompactRepository, CompactRepositoryHandler,
    DeliverPendingCopies, DeliverPendingCopiesHandler, DisableDestinationEncryption,
    DisableDestinationEncryptionHandler, EjectDestination, EjectDestinationHandler, EjectVolume,
    EjectVolumeHandler, EnableDestinationEncryption, EnableDestinationEncryptionHandler,
    ExportVersionAsZip, ExportVersionAsZipHandler, LockDestination, LockDestinationHandler,
    MoveDestinationRoot, MoveDestinationRootHandler, ObserveDestination, ObserveDestinationHandler,
    OpenRecoverySource, OpenRecoverySourceHandler, RemoveDestination, RemoveDestinationHandler,
    ResumeDestinationTransfer, ResumeDestinationTransferHandler, RotateDestinationKey,
    RotateDestinationKeyHandler, SetDestinationQuota, SetDestinationQuotaHandler, TestDestination,
    TestDestinationHandler, TransferDestination, TransferDestinationHandler,
    TrustDestinationHostKey, TrustDestinationHostKeyHandler, UnlockDestination,
    UnlockDestinationHandler, UpdateDestination, UpdateDestinationHandler,
};
use self::queries::{
    BrowseDestination, BrowseDestinationHandler, DetectRecoverySources,
    DetectRecoverySourcesHandler, DetectVolumes, DetectVolumesHandler, GetDedupRepository,
    GetDedupRepositoryHandler, GetDestinationAdvice, GetDestinationAdviceHandler,
    GetDestinationDetail, GetDestinationDetailHandler, GetDestinationTransfer,
    GetDestinationTransferHandler, GetRecoverySnapshot, GetRecoverySnapshotHandler,
    ListDestinationTransfers, ListDestinationTransfersHandler, ListDestinations,
    ListDestinationsHandler, LocateVolume, LocateVolumeHandler, PrepareDestinationEncryption,
    PrepareDestinationEncryptionHandler, PreviewDestinationQuota, PreviewDestinationQuotaHandler,
    PreviewDestinationTransfer, PreviewDestinationTransferHandler,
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
        .handler::<CompactRepository>(Arc::new(CompactRepositoryHandler::new(ctx)))
        .handler::<ExportVersionAsZip>(Arc::new(ExportVersionAsZipHandler::new(ctx)))
        .handler::<ObserveDestination>(Arc::new(ObserveDestinationHandler::new(ctx)))
        .handler::<ChangePlanTargets>(Arc::new(ChangePlanTargetsHandler::new(ctx, settings)))
        .handler::<TransferDestination>(Arc::new(TransferDestinationHandler::new(ctx)))
        .handler::<ResumeDestinationTransfer>(Arc::new(ResumeDestinationTransferHandler::new(ctx)))
        .handler::<CancelDestinationTransfer>(Arc::new(CancelDestinationTransferHandler::new(ctx)))
        .handler::<SetDestinationQuota>(Arc::new(SetDestinationQuotaHandler::new(ctx)))
        .handler::<EnableDestinationEncryption>(Arc::new(EnableDestinationEncryptionHandler::new(
            ctx,
        )))
        .handler::<ChangeDestinationPassword>(Arc::new(ChangeDestinationPasswordHandler::new(ctx)))
        .handler::<RotateDestinationKey>(Arc::new(RotateDestinationKeyHandler::new(ctx)))
        .handler::<DisableDestinationEncryption>(Arc::new(
            DisableDestinationEncryptionHandler::new(ctx),
        ))
        .handler::<UnlockDestination>(Arc::new(UnlockDestinationHandler::new(ctx)))
        .handler::<LockDestination>(Arc::new(LockDestinationHandler::new(ctx)))
        .handler::<OpenRecoverySource>(Arc::new(OpenRecoverySourceHandler::new(ctx)))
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
    use commands::{
        CheckRepositories, CheckRepositoriesHandler, RepairRepository, RepairRepositoryHandler,
        RepairVersion, RepairVersionHandler,
    };
    builder
        .handler::<DeleteVersion>(Arc::new(
            DeleteVersionHandler::new(app).with_storage(ctx.clone()),
        ))
        .handler::<VerifyVersion>(Arc::new(
            VerifyVersionHandler::new(app, ops).with_storage(ctx.clone()),
        ))
        .handler::<RepairRepository>(Arc::new(RepairRepositoryHandler::new(
            ctx,
            Arc::new(VerifyVersionHandler::new(app, ops).with_storage(ctx.clone())),
        )))
        .handler::<RepairVersion>(Arc::new(RepairVersionHandler::new(
            ctx,
            Arc::new(VerifyVersionHandler::new(app, ops).with_storage(ctx.clone())),
        )))
        .handler::<CheckRepositories>(Arc::new(CheckRepositoriesHandler::new(ctx)))
}

/// `StartRestore` and `OpenDataExplorer` refuse an encrypted version whose destinations are
/// locked (`destination_locked`, SDD §16.1). Call it after the restore and explorer
/// registrations.
#[must_use]
pub fn register_locked_overrides(
    builder: CommandBusBuilder,
    app: &crate::context::AppContext,
    restore: &crate::execution::RestoreContext,
    explorer: &crate::explorer::ExplorerContext,
    ctx: &StorageContext,
) -> CommandBusBuilder {
    use crate::commands::{
        OpenDataExplorer, OpenDataExplorerHandler, StartRestore, StartRestoreHandler,
    };
    builder
        .handler::<StartRestore>(Arc::new(
            StartRestoreHandler::new(app, restore).with_storage(ctx.clone()),
        ))
        .handler::<OpenDataExplorer>(Arc::new(
            OpenDataExplorerHandler::new(app, restore, explorer).with_storage(ctx.clone()),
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
        .handler::<PrepareDestinationEncryption>(Arc::new(
            PrepareDestinationEncryptionHandler::new(ctx),
        ))
        .handler::<GetDestinationAdvice>(Arc::new(GetDestinationAdviceHandler::new(ctx)))
        .handler::<GetDedupRepository>(Arc::new(GetDedupRepositoryHandler::new(ctx)))
}

/// The queries of the recovery from the copies (SDD §16.2), which need the adapters of the
/// repository files.
#[must_use]
pub fn register_recovery_queries(
    builder: QueryBusBuilder,
    ctx: &StorageContext,
    finder: Arc<dyn ports::RepositoryFinder>,
    catalog: Arc<dyn ports::CatalogSnapshotCodec>,
) -> QueryBusBuilder {
    builder
        .handler::<DetectRecoverySources>(Arc::new(DetectRecoverySourcesHandler::new(ctx, finder)))
        .handler::<GetRecoverySnapshot>(Arc::new(GetRecoverySnapshotHandler::new(ctx, catalog)))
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

/// React-query keys to refetch after a storage event (`['destinations']`, the schematic, the
/// registry of copies and, only when the repository changes, `['dedupRepository', id]`).
#[must_use]
pub fn invalidated_keys(event: &StorageEvent) -> Vec<Vec<String>> {
    let key = |k: &str| vec![k.to_owned()];
    let destination =
        |id: arka_domain::shared::DestinationId| vec!["destination".to_owned(), id.to_string()];
    let dedup =
        |id: arka_domain::shared::DestinationId| vec!["dedupRepository".to_owned(), id.to_string()];
    let id = event.destination_id();
    match event {
        // A change of status, quota or speed does not touch the repository: the dedup card
        // keeps its data (it has its own key, not the whole `destinations` list).
        StorageEvent::DestinationAdded { .. }
        | StorageEvent::DestinationUpdated { .. }
        | StorageEvent::DestinationRemoved { .. }
        | StorageEvent::DestinationConnected { .. }
        | StorageEvent::DestinationDisconnected { .. }
        | StorageEvent::DestinationError { .. }
        | StorageEvent::DestinationQuotaChanged { .. }
        | StorageEvent::DestinationQuotaExceeded { .. }
        | StorageEvent::DestinationQuotaRestored { .. }
        | StorageEvent::DestinationBandwidthChanged { .. } => vec![
            key("destinations"),
            destination(id),
            key("schematic"),
            key("activity"),
            key("space"),
        ],
        // Encryption changes what the next writes put in the repository.
        StorageEvent::DestinationEncryptionEnabled { .. }
        | StorageEvent::DestinationEncryptionDisabled { .. }
        | StorageEvent::DestinationPasswordChanged { .. }
        | StorageEvent::DestinationKeyRotated { .. }
        | StorageEvent::DedupRepositoryInitialized { .. }
        | StorageEvent::DedupRepositoryPruned { .. }
        | StorageEvent::DedupRepositoryDamaged { .. } => vec![
            key("destinations"),
            destination(id),
            key("schematic"),
            key("activity"),
            key("space"),
            dedup(id),
        ],
        // A transfer writes the target repository and may delete trees from the source.
        StorageEvent::DestinationTransferStarted { to, .. }
        | StorageEvent::DestinationTransferCompleted { to, .. }
        | StorageEvent::DestinationTransferFailed { to, .. }
        | StorageEvent::DestinationTransferCancelled { to, .. } => vec![
            key("destinations"),
            destination(id),
            destination(*to),
            key("transfers"),
            key("schematic"),
            key("plans"),
            key("versions"),
            key("activity"),
            dedup(id),
            dedup(*to),
        ],
        StorageEvent::DestinationSpeedMeasured { .. } => {
            vec![key("destinations"), destination(id), key("schematic")]
        }
        StorageEvent::VersionCopyStored { plan_id, .. }
        | StorageEvent::VersionCopyDeleted { plan_id, .. } => vec![
            key("destinations"),
            destination(id),
            key("schematic"),
            key("versions"),
            vec!["plan".to_owned(), plan_id.to_string()],
            key("activity"),
            dedup(id),
        ],
        // Pending or failed: the copy is not in the repository yet.
        StorageEvent::VersionCopyPending { plan_id, .. }
        | StorageEvent::VersionCopyFailed { plan_id, .. } => vec![
            key("destinations"),
            destination(id),
            key("schematic"),
            key("versions"),
            vec!["plan".to_owned(), plan_id.to_string()],
            key("activity"),
        ],
    }
}
