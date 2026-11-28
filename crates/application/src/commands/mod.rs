//! Commands of the MVP (SDD §9.2): one use case per file, each with its handler.

mod add_access;
mod cancel_run;
mod change_retention;
pub(crate) mod create_plan;
mod create_server_group;
mod delete_plan;
mod delete_server_group;
mod delete_version;
mod disable_plan;
mod duplicate_plan;
mod enable_plan;
mod explorer_close;
mod explorer_open;
mod group_plans;
pub mod inputs;
mod move_server_to_group;
mod pin_version;
mod register_server;
mod remove_access;
mod remove_server;
mod rename_server_group;
mod reorder_server_groups;
mod restore_cancel;
pub mod restore_inputs;
mod restore_start;
mod run_plan_now;
mod run_server_group_now;
mod set_server_appearance;
mod set_server_group_appearance;
mod set_server_group_plans;
mod test_access;
mod test_tunnel;
mod trust_host_key;
mod unpin_version;
mod update_plan;
mod update_server;
mod update_settings;
mod upload_image;

use std::sync::Arc;

pub use add_access::{AddAccess, AddAccessHandler};
pub use cancel_run::{CancelRun, CancelRunHandler};
pub use change_retention::{ChangeRetention, ChangeRetentionHandler};
pub use create_plan::{CreatePlan, CreatePlanHandler};
pub use create_server_group::{CreateServerGroup, CreateServerGroupHandler};
pub use delete_plan::{DeletePlan, DeletePlanHandler};
pub use delete_server_group::{DeleteServerGroup, DeleteServerGroupHandler};
pub use delete_version::{DeleteVersion, DeleteVersionHandler};
pub use disable_plan::{DisablePlan, DisablePlanHandler};
pub use duplicate_plan::{DuplicatePlan, DuplicatePlanHandler};
pub use enable_plan::{EnablePlan, EnablePlanHandler};
pub use explorer_close::{CloseDataExplorer, ExplorerSessionHandler, StopExplorerQuery};
pub use explorer_open::{OpenDataExplorer, OpenDataExplorerHandler};
pub use move_server_to_group::{MoveServerToGroup, MoveServerToGroupHandler};
pub use pin_version::{PinVersion, PinVersionHandler};
pub use register_server::{RegisterServer, RegisterServerHandler};
pub use remove_access::{RemoveAccess, RemoveAccessHandler};
pub use remove_server::{RemoveServer, RemoveServerHandler};
pub use rename_server_group::{RenameServerGroup, RenameServerGroupHandler};
pub use reorder_server_groups::{ReorderServerGroups, ReorderServerGroupsHandler};
pub use run_plan_now::{RunPlanNow, RunPlanNowHandler};
pub use run_server_group_now::{RunServerGroupNow, RunServerGroupNowHandler};
pub use set_server_appearance::{SetServerAppearance, SetServerAppearanceHandler};
pub use set_server_group_appearance::{SetServerGroupAppearance, SetServerGroupAppearanceHandler};
pub use set_server_group_plans::{
    DisableServerGroupPlans, EnableServerGroupPlans, SetServerGroupPlansHandler,
};
pub use test_access::{TestAccess, TestAccessHandler};
pub use test_tunnel::{TestTunnel, TestTunnelHandler};
pub use trust_host_key::{TrustHostKey, TrustHostKeyHandler};
pub use unpin_version::{UnpinVersion, UnpinVersionHandler};
pub use update_plan::{UpdatePlan, UpdatePlanHandler};
pub use update_server::{UpdateServer, UpdateServerHandler};
pub use update_settings::{UpdateSettings, UpdateSettingsHandler};
pub use upload_image::{UploadImage, UploadImageHandler};

pub use restore_cancel::{CancelRestore, CancelRestoreHandler};
pub use restore_inputs::{RestoreItemInput, RestoreTargetInput};
pub use restore_start::{StartRestore, StartRestoreHandler};

use crate::bus::CommandBusBuilder;
use crate::context::AppContext;

/// Registers the handler of every MVP command.
#[must_use]
pub fn register_all(builder: CommandBusBuilder, ctx: &AppContext) -> CommandBusBuilder {
    // One `RunPlanNow` handler for the bus and the group action: it serialises the queueing.
    let run_now = Arc::new(RunPlanNowHandler::new(ctx));
    let group_plans = Arc::new(SetServerGroupPlansHandler::new(ctx));
    builder
        .handler::<RegisterServer>(Arc::new(RegisterServerHandler::new(ctx)))
        .handler::<UpdateServer>(Arc::new(UpdateServerHandler::new(ctx)))
        .handler::<AddAccess>(Arc::new(AddAccessHandler::new(ctx)))
        .handler::<RemoveAccess>(Arc::new(RemoveAccessHandler::new(ctx)))
        .handler::<RemoveServer>(Arc::new(RemoveServerHandler::new(ctx)))
        .handler::<TestAccess>(Arc::new(TestAccessHandler::new(ctx)))
        .handler::<TestTunnel>(Arc::new(TestTunnelHandler::new(ctx)))
        .handler::<TrustHostKey>(Arc::new(TrustHostKeyHandler::new(ctx)))
        .handler::<CreatePlan>(Arc::new(CreatePlanHandler::new(ctx)))
        .handler::<UpdatePlan>(Arc::new(UpdatePlanHandler::new(ctx)))
        .handler::<ChangeRetention>(Arc::new(ChangeRetentionHandler::new(ctx)))
        .handler::<EnablePlan>(Arc::new(EnablePlanHandler::new(ctx)))
        .handler::<DisablePlan>(Arc::new(DisablePlanHandler::new(ctx)))
        .handler::<DeletePlan>(Arc::new(DeletePlanHandler::new(ctx)))
        .handler::<DuplicatePlan>(Arc::new(DuplicatePlanHandler::new(ctx)))
        .handler::<RunPlanNow>(run_now.clone())
        .handler::<CancelRun>(Arc::new(CancelRunHandler::new(ctx)))
        .handler::<PinVersion>(Arc::new(PinVersionHandler::new(ctx)))
        .handler::<UnpinVersion>(Arc::new(UnpinVersionHandler::new(ctx)))
        .handler::<DeleteVersion>(Arc::new(DeleteVersionHandler::new(ctx)))
        .handler::<UpdateSettings>(Arc::new(UpdateSettingsHandler::new(ctx)))
        .handler::<CreateServerGroup>(Arc::new(CreateServerGroupHandler::new(ctx)))
        .handler::<RenameServerGroup>(Arc::new(RenameServerGroupHandler::new(ctx)))
        .handler::<ReorderServerGroups>(Arc::new(ReorderServerGroupsHandler::new(ctx)))
        .handler::<DeleteServerGroup>(Arc::new(DeleteServerGroupHandler::new(ctx)))
        .handler::<MoveServerToGroup>(Arc::new(MoveServerToGroupHandler::new(ctx)))
        .handler::<RunServerGroupNow>(Arc::new(RunServerGroupNowHandler::new(ctx, run_now)))
        .handler::<EnableServerGroupPlans>(group_plans.clone())
        .handler::<DisableServerGroupPlans>(group_plans)
        .handler::<SetServerAppearance>(Arc::new(SetServerAppearanceHandler::new(ctx)))
        .handler::<SetServerGroupAppearance>(Arc::new(SetServerGroupAppearanceHandler::new(ctx)))
        .handler::<UploadImage>(Arc::new(UploadImageHandler::new(ctx)))
}

/// Registers the restore commands (SDD §6.12), which also need the
/// [`RestoreContext`](crate::execution::RestoreContext).
#[must_use]
pub fn register_restore(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    restore: &crate::execution::RestoreContext,
) -> CommandBusBuilder {
    builder
        .handler::<StartRestore>(Arc::new(StartRestoreHandler::new(ctx, restore)))
        .handler::<CancelRestore>(Arc::new(CancelRestoreHandler::new(ctx, restore)))
}

/// Registers the commands of the data explorer (SDD §14.13): opening an explorer (its
/// conversion), closing it and stopping a statement.
#[must_use]
pub fn register_explorer(
    builder: CommandBusBuilder,
    ctx: &AppContext,
    restore: &crate::execution::RestoreContext,
    explorer: &crate::explorer::ExplorerContext,
) -> CommandBusBuilder {
    let sessions = ExplorerSessionHandler::new(explorer);
    builder
        .handler::<OpenDataExplorer>(Arc::new(OpenDataExplorerHandler::new(
            ctx, restore, explorer,
        )))
        .handler::<CloseDataExplorer>(sessions.clone())
        .handler::<StopExplorerQuery>(sessions)
}
