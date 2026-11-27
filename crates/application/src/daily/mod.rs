//! Daily operations (4-ops): scripts before and after a copy (SDD §10.12), run conditions
//! and waking the computer (§10.13), the periodic report and e-mail (§10.14), the calendar
//! of copies (§14.16) and the import of `~/.ssh/config` (§14.4).
//!
//! The commands and queries live here with their ports; the composition root registers them
//! with [`register_commands`] and [`register_queries`], gives the scheduler the
//! [`conditions::ConditionGate`] and the [`ports::DeferredRuns`], the pipeline the
//! [`hooks::HookRunner`], and the notification centre the [`email::EmailAlerts`].

pub mod calendar;
pub mod commands;
pub mod conditions;
mod context;
pub mod dto;
pub mod email;
pub mod hooks;
pub mod ports;
pub mod queries;
pub mod report;
pub mod report_service;
pub mod ssh_import;

#[cfg(any(test, feature = "testing"))]
pub mod testing;

#[cfg(test)]
mod tests;

use std::sync::Arc;

pub use context::DailyContext;

use self::commands::{
    ImportSshHosts, ImportSshHostsHandler, SendReportNow, SendReportNowHandler, SetEmailPassword,
    SetEmailPasswordHandler, TestEmail, TestEmailHandler, TestHook, TestHookHandler,
    UpdateDailySettings, UpdateDailySettingsHandler,
};
use self::queries::{
    CheckRunConditions, CheckRunConditionsHandler, ExportReportHtml, ExportReportHtmlHandler,
    GetCalendar, GetCalendarHandler, GetDailySettings, GetDailySettingsHandler, GetWeeklyReport,
    GetWeeklyReportHandler, ListDeferredRuns, ListDeferredRunsHandler, PreviewRetime,
    PreviewRetimeHandler, PreviewSshImport, PreviewSshImportHandler,
};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::context::AppContext;

/// Registers the commands of the daily operations.
#[must_use]
pub fn register_commands(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    daily: &DailyContext,
) -> CommandBusBuilder {
    builder
        .handler::<UpdateDailySettings>(Arc::new(UpdateDailySettingsHandler::new(ctx, daily)))
        .handler::<SetEmailPassword>(Arc::new(SetEmailPasswordHandler::new(ctx, daily)))
        .handler::<TestEmail>(Arc::new(TestEmailHandler::new(ctx, daily)))
        .handler::<TestHook>(Arc::new(TestHookHandler::new(ctx, daily)))
        .handler::<ImportSshHosts>(Arc::new(ImportSshHostsHandler::new(ctx, daily)))
        .handler::<SendReportNow>(Arc::new(SendReportNowHandler::new(ctx, daily)))
}

/// Registers the queries of the daily operations.
#[must_use]
pub fn register_queries(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    daily: &DailyContext,
) -> QueryBusBuilder {
    builder
        .handler::<GetDailySettings>(Arc::new(GetDailySettingsHandler::new(ctx, daily)))
        .handler::<CheckRunConditions>(Arc::new(CheckRunConditionsHandler::new(ctx, daily)))
        .handler::<ListDeferredRuns>(Arc::new(ListDeferredRunsHandler::new(daily)))
        .handler::<GetWeeklyReport>(Arc::new(GetWeeklyReportHandler::new(ctx, daily)))
        .handler::<ExportReportHtml>(Arc::new(ExportReportHtmlHandler::new(ctx, daily)))
        .handler::<GetCalendar>(Arc::new(GetCalendarHandler::new(ctx, daily)))
        .handler::<PreviewRetime>(Arc::new(PreviewRetimeHandler::new(ctx)))
        .handler::<PreviewSshImport>(Arc::new(PreviewSshImportHandler::new(ctx, daily)))
}

/// React-query keys to refetch after a change of the deferred runs (the lines of the
/// schematic and the calendar).
#[must_use]
pub fn deferred_invalidated_keys() -> Vec<Vec<String>> {
    vec![vec!["deferred".to_owned()], vec!["calendar".to_owned()]]
}

/// React-query keys to refetch after a change of the settings of this package.
#[must_use]
pub fn settings_invalidated_keys() -> Vec<Vec<String>> {
    vec![vec!["daily".to_owned()], vec!["activity".to_owned()]]
}
