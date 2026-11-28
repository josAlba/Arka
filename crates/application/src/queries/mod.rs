//! Queries of the MVP (SDD §9.3): one per file, each with its handler. They never mutate.

mod browse_source;
mod compare_versions;
mod explorer_browse;
mod explorer_cell;
mod explorer_export;
mod explorer_get;
mod explorer_preview;
mod explorer_query;
mod explorer_support;
mod export_version_report;
mod get_image;
mod get_plan;
mod get_plan_detail;
mod get_run_detail;
mod get_schematic;
mod get_server;
mod get_settings;
mod get_version_report;
pub(crate) mod groups;
mod index_support;
#[cfg(test)]
mod index_tests;
pub mod line_state;
mod list_activity;
mod list_databases;
mod list_plans;
mod list_run_outcomes;
mod list_server_groups;
mod list_servers;
mod list_version_files;
mod list_versions;
pub(crate) mod nodes;
mod preview_file_selection;
mod preview_retention;
mod preview_schedule;
mod report_html;
mod restore_contents;
mod restore_detail;
mod restore_list;
mod restore_plan;
mod restore_preview;
pub mod restore_support;
mod search_files;

use std::sync::Arc;

pub use browse_source::{BrowseSource, BrowseSourceHandler};
pub use compare_versions::{CompareVersions, CompareVersionsHandler};
pub use explorer_browse::{
    BrowseExplorerTable, BrowseExplorerTableHandler, ExplorerFilterInput, ExplorerFilterOp,
    ExplorerSortInput,
};
pub use explorer_cell::{GetExplorerCell, GetExplorerCellHandler};
pub use explorer_export::{ExportExplorerResult, ExportExplorerResultHandler};
pub use explorer_get::{GetDataExplorer, GetDataExplorerHandler};
pub use explorer_preview::{PreviewDataExplorer, PreviewDataExplorerHandler};
pub use explorer_query::{RunExplorerQuery, RunExplorerQueryHandler};
pub use export_version_report::{ExportVersionReport, ExportVersionReportHandler};
pub use get_image::{GetImage, GetImageHandler, ImageData};
pub use get_plan::{GetPlan, GetPlanHandler, PlanDefinitionDto};
pub use get_plan_detail::{GetPlanDetail, GetPlanDetailHandler};
pub use get_run_detail::{GetRunDetail, GetRunDetailHandler};
pub use get_schematic::{GetSchematic, GetSchematicHandler};
pub use get_server::{GetServer, GetServerHandler};
pub use get_settings::{GetSettings, GetSettingsHandler};
pub use get_version_report::{GetVersionReport, GetVersionReportHandler};
pub use groups::UNGROUPED;
pub use line_state::{LineFacts, aggregate_line_state, line_state};
pub use list_activity::{ActivityFilterInput, ListActivity, ListActivityHandler};
pub use list_databases::{
    CoveredDatabaseDto, DatabaseAccessDto, DatabaseListDto, ListDatabases, ListDatabasesHandler,
};
pub use list_plans::{ListPlans, ListPlansHandler};
pub use list_run_outcomes::{ListRunOutcomes, ListRunOutcomesHandler};
pub use list_server_groups::{ListServerGroups, ListServerGroupsHandler};
pub use list_servers::{ListServers, ListServersHandler};
pub use list_version_files::{ListVersionFiles, ListVersionFilesHandler};
pub use list_versions::{ListVersions, ListVersionsHandler, VersionFilterInput};
pub use preview_file_selection::{PreviewFileSelection, PreviewFileSelectionHandler};
pub use preview_retention::{PreviewRetention, PreviewRetentionHandler};
pub use preview_schedule::{PreviewSchedule, PreviewScheduleHandler};
pub use search_files::{DEFAULT_SEARCH_LIMIT, MAX_SEARCH_LIMIT, SearchFiles, SearchFilesHandler};

pub(crate) use restore_contents::open_version;
pub use restore_contents::{GetVersionContents, GetVersionContentsHandler};
pub use restore_detail::{GetRestoreDetail, GetRestoreDetailHandler, restore_log_id};
pub use restore_list::{ListRestores, ListRestoresHandler};
pub use restore_plan::{GetRestorePlan, GetRestorePlanHandler};
pub use restore_preview::{PreviewRestore, PreviewRestoreHandler};
pub use restore_support::{item_dto, restore_summary, target_dto};

use crate::bus::QueryBusBuilder;
use crate::context::AppContext;

/// Registers the handler of every MVP query.
#[must_use]
pub fn register_all(builder: QueryBusBuilder, ctx: &AppContext) -> QueryBusBuilder {
    builder
        .handler::<GetSchematic>(Arc::new(GetSchematicHandler::new(ctx)))
        .handler::<GetPlanDetail>(Arc::new(GetPlanDetailHandler::new(ctx)))
        .handler::<GetPlan>(Arc::new(GetPlanHandler::new(ctx)))
        .handler::<ListVersions>(Arc::new(ListVersionsHandler::new(ctx)))
        .handler::<ListActivity>(Arc::new(ListActivityHandler::new(ctx)))
        .handler::<GetRunDetail>(Arc::new(GetRunDetailHandler::new(ctx)))
        .handler::<ListPlans>(Arc::new(ListPlansHandler::new(ctx)))
        .handler::<ListDatabases>(Arc::new(ListDatabasesHandler::new(ctx)))
        .handler::<ListServers>(Arc::new(ListServersHandler::new(ctx)))
        .handler::<GetServer>(Arc::new(GetServerHandler::new(ctx)))
        .handler::<PreviewSchedule>(Arc::new(PreviewScheduleHandler::new(ctx)))
        .handler::<PreviewRetention>(Arc::new(PreviewRetentionHandler::new(ctx)))
        .handler::<BrowseSource>(Arc::new(BrowseSourceHandler::new(ctx)))
        .handler::<PreviewFileSelection>(Arc::new(PreviewFileSelectionHandler::new(ctx)))
        .handler::<ListRunOutcomes>(Arc::new(ListRunOutcomesHandler::new(ctx)))
        .handler::<GetSettings>(Arc::new(GetSettingsHandler::new(ctx)))
        .handler::<ListServerGroups>(Arc::new(ListServerGroupsHandler::new(ctx)))
        .handler::<GetImage>(Arc::new(GetImageHandler::new(ctx)))
}

/// Registers the restore queries (SDD §14.9), which also need the
/// [`RestoreContext`](crate::execution::RestoreContext), and the queries over the index of
/// the versions ([`register_index`]).
#[must_use]
pub fn register_restore(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    restore: &crate::execution::RestoreContext,
) -> QueryBusBuilder {
    let builder = register_index(builder, ctx, restore);
    builder
        .handler::<GetRestorePlan>(Arc::new(GetRestorePlanHandler::new(ctx)))
        .handler::<GetVersionContents>(Arc::new(GetVersionContentsHandler::new(ctx, restore)))
        .handler::<PreviewRestore>(Arc::new(PreviewRestoreHandler::new(ctx, restore)))
        .handler::<ListRestores>(Arc::new(ListRestoresHandler::new(ctx, restore)))
        .handler::<GetRestoreDetail>(Arc::new(GetRestoreDetailHandler::new(ctx)))
}

/// Registers the queries over the index of the versions (SDD §12.3): the report, the files of
/// a version, the search in every version, the comparison and the HTML export.
#[must_use]
pub fn register_index(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    restore: &crate::execution::RestoreContext,
) -> QueryBusBuilder {
    builder
        .handler::<GetVersionReport>(Arc::new(GetVersionReportHandler::new(ctx, restore)))
        .handler::<ListVersionFiles>(Arc::new(ListVersionFilesHandler::new(ctx, restore)))
        .handler::<SearchFiles>(Arc::new(SearchFilesHandler::new(ctx, restore)))
        .handler::<CompareVersions>(Arc::new(CompareVersionsHandler::new(ctx, restore)))
        .handler::<ExportVersionReport>(Arc::new(ExportVersionReportHandler::new(ctx, restore)))
}

/// Registers the queries of the data explorer (SDD §14.13): the dialog before opening, the
/// session, the pages of a table, a whole cell, the SQL and its export.
#[must_use]
pub fn register_explorer(
    builder: QueryBusBuilder,
    ctx: &AppContext,
    restore: &crate::execution::RestoreContext,
    explorer: &crate::explorer::ExplorerContext,
) -> QueryBusBuilder {
    builder
        .handler::<PreviewDataExplorer>(Arc::new(PreviewDataExplorerHandler::new(
            ctx, restore, explorer,
        )))
        .handler::<GetDataExplorer>(Arc::new(GetDataExplorerHandler::new(explorer)))
        .handler::<BrowseExplorerTable>(Arc::new(BrowseExplorerTableHandler::new(explorer)))
        .handler::<GetExplorerCell>(Arc::new(GetExplorerCellHandler::new(explorer)))
        .handler::<RunExplorerQuery>(Arc::new(RunExplorerQueryHandler::new(explorer)))
        .handler::<ExportExplorerResult>(Arc::new(ExportExplorerResultHandler::new(explorer)))
}
