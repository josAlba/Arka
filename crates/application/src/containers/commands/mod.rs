//! Commands of the Containers context (SDD §9.2): one use case per file.

mod change_group_appearance;
mod create_group;
mod delete_group;
mod logs;
mod mark_unreachable;
mod move_container;
mod observe;
mod pause;
mod rename_group;
mod reorder_groups;
mod run_action;
mod set_db_credentials;
mod set_monitoring;
mod set_selectors;

pub use change_group_appearance::{
    ChangeContainerGroupAppearance, ChangeContainerGroupAppearanceHandler,
};
pub use create_group::{CreateContainerGroup, CreateContainerGroupHandler};
pub use delete_group::{DeleteContainerGroup, DeleteContainerGroupHandler};
pub use logs::{
    CloseContainerLogs, CloseContainerLogsHandler, MAX_TAIL, OpenContainerLogs,
    OpenContainerLogsHandler,
};
pub use mark_unreachable::{MarkDockerUnreachable, MarkDockerUnreachableHandler};
pub use move_container::{MoveContainerToGroup, MoveContainerToGroupHandler};
pub use observe::{ObserveContainers, ObserveContainersHandler};
pub use pause::{
    PauseContainerMonitoring, PauseContainerMonitoringHandler, ResumeContainerMonitoring,
};
pub use rename_group::{RenameContainerGroup, RenameContainerGroupHandler};
pub use reorder_groups::{ReorderContainerGroups, ReorderContainerGroupsHandler};
pub use run_action::{RunContainerAction, RunContainerActionHandler};
pub use set_db_credentials::{SetContainerDbCredentials, SetContainerDbCredentialsHandler};
pub use set_monitoring::{SetContainerMonitoring, SetContainerMonitoringHandler};
pub use set_selectors::{SetContainerGroupSelectors, SetContainerGroupSelectorsHandler};

use arka_domain::shared::IconRef;

use crate::dto::IconRefDto;
use crate::error::AppError;

/// Container groups take icons of the library only (uploaded images belong to servers and
/// server groups, whose cleanup knows them).
pub(crate) fn library_icon(icon: Option<&IconRefDto>) -> Result<Option<IconRef>, AppError> {
    let icon = icon.map(IconRef::try_from).transpose()?;
    if let Some(IconRef::Image(_)) = icon {
        return Err(arka_domain::DomainError::InvalidValue {
            field: "icon",
            reason: "container groups use icons of the library".to_owned(),
        }
        .into());
    }
    Ok(icon)
}
