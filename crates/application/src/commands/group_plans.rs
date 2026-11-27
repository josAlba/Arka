//! Shared by the group actions (`RunServerGroupNow`, `Enable/DisableServerGroupPlans`): the
//! live plans of the servers of a group. The group has no tasks of its own (SDD §6.10).

use arka_domain::shared::ServerGroupId;
use arka_domain::tasks::BackupPlan;

use crate::error::AppError;
use crate::ports::{PlanRepository, ServerGroupRepository, ServerRepository};
use crate::support::load_group;

pub(crate) async fn plans_of_group(
    groups: &dyn ServerGroupRepository,
    servers: &dyn ServerRepository,
    plans: &dyn PlanRepository,
    group: ServerGroupId,
) -> Result<Vec<BackupPlan>, AppError> {
    load_group(groups, group).await?;
    let mut out = Vec::new();
    for server in servers.list().await? {
        if server.group() == Some(group) {
            out.extend(plans.list_by_server(server.id()).await?);
        }
    }
    Ok(out)
}
