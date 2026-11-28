//! Operations (SDD §10.8): system notifications and the webhook (RF-21), the periodic
//! verification of the stored versions (RF-22), `RebuildCatalog` (RF-25) and the export /
//! import of the configuration in XML (RF-22b, SDD §9.5).
//!
//! The commands and queries live here with their ports and contract; the composition root
//! registers them with [`register_commands`] and [`register_queries`] and drives the
//! [`notifications::NotificationCenter`] from the domain events.

pub mod alerts;
pub mod commands;
pub mod config;
mod context;
pub mod dto;
pub mod notifications;
pub mod ports;
pub mod queries;
mod rebuild;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

pub use context::OpsContext;

use self::commands::{
    ApplyAlertSignals, ApplyAlertSignalsHandler, ClearResolvedAlerts, ClearResolvedAlertsHandler,
    ImportConfig, ImportConfigHandler, MarkAlertsRead, MarkAlertsReadHandler, RebuildCatalog,
    RebuildCatalogHandler, ResolveAlert, ResolveAlertHandler, SetWebhook, SetWebhookHandler,
    StartVerification, StartVerificationHandler, TestWebhook, TestWebhookHandler, VerifyVersion,
    VerifyVersionHandler,
};
use self::queries::{
    ExportConfig, ExportConfigHandler, GetAlertSummary, GetAlertSummaryHandler,
    GetVerificationStatus, GetVerificationStatusHandler, ListAlerts, ListAlertsHandler,
    PreviewImport, PreviewImportHandler, PreviewRebuildCatalog, PreviewRebuildCatalogHandler,
};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::context::AppContext;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Registers the commands of the operations context.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    ops: &OpsContext,
) -> CommandBusBuilder {
    builder
        .handler::<VerifyVersion>(Arc::new(VerifyVersionHandler::new(ctx, ops)))
        .handler::<StartVerification>(Arc::new(StartVerificationHandler::new(ops)))
        .handler::<RebuildCatalog>(Arc::new(RebuildCatalogHandler::new(ctx, ops)))
        .handler::<SetWebhook>(Arc::new(SetWebhookHandler::new(ctx)))
        .handler::<TestWebhook>(Arc::new(TestWebhookHandler::new(ctx, ops)))
        .handler::<ImportConfig>(Arc::new(ImportConfigHandler::new(ctx, ops)))
        .handler::<ApplyAlertSignals>(Arc::new(ApplyAlertSignalsHandler::new(ctx, ops)))
        .handler::<MarkAlertsRead>(Arc::new(MarkAlertsReadHandler::new(ctx, ops)))
        .handler::<ResolveAlert>(Arc::new(ResolveAlertHandler::new(ctx, ops)))
        .handler::<ClearResolvedAlerts>(Arc::new(ClearResolvedAlertsHandler::new(ctx, ops)))
}

/// Registers the queries of the operations context.
#[must_use]
pub fn register_queries(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    ops: &OpsContext,
) -> QueryBusBuilder {
    builder
        .handler::<GetVerificationStatus>(Arc::new(GetVerificationStatusHandler::new(ctx, ops)))
        .handler::<PreviewRebuildCatalog>(Arc::new(PreviewRebuildCatalogHandler::new(ctx, ops)))
        .handler::<ExportConfig>(Arc::new(ExportConfigHandler::new(ctx, ops)))
        .handler::<PreviewImport>(Arc::new(PreviewImportHandler::new(ctx, ops)))
        .handler::<ListAlerts>(Arc::new(ListAlertsHandler::new(ctx, ops)))
        .handler::<GetAlertSummary>(Arc::new(GetAlertSummaryHandler::new(ctx, ops)))
}
