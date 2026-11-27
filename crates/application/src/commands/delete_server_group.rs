//! `DeleteServerGroup`: its servers go to "Sin grupo" and the remaining groups close the gap,
//! all in the same transaction. Servers are never deleted.

use std::sync::Arc;

use arka_domain::inventory::compact_positions;
use arka_domain::shared::ServerGroupId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, ImageRepository, ServerGroupRepository, ServerRepository};
use crate::support::{load_group, parse_id, release_image};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DeleteServerGroup {
    pub group_id: String,
}

impl Command for DeleteServerGroup {
    type Output = ();
    const NAME: &'static str = "DeleteServerGroup";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerGroupId>(&self.group_id).map(drop)
    }
}

pub struct DeleteServerGroupHandler {
    groups: Arc<dyn ServerGroupRepository>,
    servers: Arc<dyn ServerRepository>,
    images: Arc<dyn ImageRepository>,
    clock: Arc<dyn Clock>,
}

impl DeleteServerGroupHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            groups: ctx.server_groups.clone(),
            servers: ctx.servers.clone(),
            images: ctx.images.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<DeleteServerGroup> for DeleteServerGroupHandler {
    async fn handle(&self, cmd: DeleteServerGroup) -> Result<(), AppError> {
        let mut group = load_group(&*self.groups, parse_id(&cmd.group_id)?).await?;
        let now = self.clock.now();
        for mut server in self.servers.list().await? {
            if server.group() == Some(group.id()) {
                server.move_to_group(None, now);
                self.servers.save(&mut server).await?;
            }
        }
        group.delete(now);
        self.groups.delete(&mut group).await?;
        let mut rest = self.groups.list().await?;
        let moved = compact_positions(&mut rest);
        for g in rest.iter_mut().filter(|g| moved.contains(&g.id())) {
            self.groups.save(g).await?;
        }
        release_image(&*self.images, group.appearance().image(), None).await?;
        tracing::info!(group_id = %group.id(), "server group deleted");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn servers_go_to_no_group_and_positions_close_the_gap() {
        let env = TestEnv::new();
        let prod = env.seed_group("Producción");
        let clients = env.seed_group("Clientes");
        let mut web = env.seed_server("web-01", vec![mysql_access()]);
        env.seed_membership(&mut web, Some(prod.id()));
        block_on(env.commands().dispatch(DeleteServerGroup {
            group_id: prod.id().to_string(),
        }))
        .unwrap();
        assert!(env.group(prod.id()).is_none());
        assert_eq!(env.server(web.id()).group(), None, "the server stays");
        assert_eq!(env.group(clients.id()).unwrap().position(), 0);
        assert_eq!(env.events_named("ServerMovedToGroup"), 1);
        assert_eq!(env.events_named("ServerGroupDeleted"), 1);
    }
}
