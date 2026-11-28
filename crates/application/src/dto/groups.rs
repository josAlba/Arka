//! Server groups (SDD §6.10): the group summary of `ListServerGroups` /
//! `GetSchematic` and the report of `RunServerGroupNow`.

use super::{IdentityDto, LineState};

/// A server group with its aggregates (`ListServerGroups`, `SchematicDto.groups`).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ServerGroupDto {
    pub id: String,
    pub name: String,
    /// Its colour (own or the app accent) and icon.
    pub identity: IdentityDto,
    /// 0-based, consecutive.
    pub position: u32,
    pub server_count: u32,
    /// Live tasks of its servers.
    pub plan_count: u32,
    /// Enabled tasks (the "Activar / Desactivar" switch of the header).
    pub enabled_plan_count: u32,
    /// Tasks copying right now.
    pub copying_count: u32,
    /// Most relevant line state of its tasks (copying > error > offline > warning > pending
    /// > healthy > disabled). `disabled` when it has no tasks.
    pub state: LineState,
    /// Space its available versions use on this Mac.
    pub stored_bytes: u64,
}

/// Output of `RunServerGroupNow`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GroupRunDto {
    /// Ids of the runs queued.
    pub queued: Vec<String>,
    /// Tasks that were already copying (a `Skipped` run is recorded for each).
    pub already_running: u32,
    /// Enabled tasks whose server is offline (nothing is recorded).
    pub offline: u32,
}
