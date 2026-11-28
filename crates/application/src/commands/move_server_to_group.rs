//! `MoveServerToGroup`: also what dragging a server between containers dispatches.

use std::sync::Arc;

use arka_domain::shared::{ServerGroupId, ServerId};
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, ServerGroupRepository, ServerRepository};
use crate::support::{load_group, load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct MoveServerToGroup {
    pub server_id: String,
    /// `None` = "Sin grupo".
    #[cfg_attr(feature = "ipc", serde(default))]
    pub group_id: Option<String>,
}

impl Command for MoveServerToGroup {
    type Output = ();
    const NAME: &'static str = "MoveServerToGroup";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        self.group_id
            .as_deref()
            .map(parse_id::<ServerGroupId>)
            .transpose()
            .map(drop)
    }
}

pub struct MoveServerToGroupHandler {
    servers: Arc<dyn ServerRepository>,
    groups: Arc<dyn ServerGroupRepository>,
    clock: Arc<dyn Clock>,
}

impl MoveServerToGroupHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            groups: ctx.server_groups.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<MoveServerToGroup> for MoveServerToGroupHandler {
    async fn handle(&self, cmd: MoveServerToGroup) -> Result<(), AppError> {
        let mut server = load_server(&*self.servers, parse_id(&cmd.server_id)?).await?;
        let group = match cmd.group_id.as_deref() {
            Some(raw) => Some(load_group(&*self.groups, parse_id(raw)?).await?.id()),
            None => None,
        };
        server.move_to_group(group, self.clock.now());
        self.servers.save(&mut server).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn moves_between_groups_and_out() {
        let env = TestEnv::new();
        let prod = env.seed_group("Producción");
        let web = env.seed_server("web-01", vec![mysql_access()]);
        let to = |group: Option<String>| MoveServerToGroup {
            server_id: web.id().to_string(),
            group_id: group,
        };
        block_on(env.commands().dispatch(to(Some(prod.id().to_string())))).unwrap();
        assert_eq!(env.server(web.id()).group(), Some(prod.id()));
        block_on(env.commands().dispatch(to(None))).unwrap();
        assert_eq!(env.server(web.id()).group(), None);
        assert_eq!(env.events_named("ServerMovedToGroup"), 2);
    }

    #[test]
    fn the_group_must_exist() {
        let env = TestEnv::new();
        let web = env.seed_server("web-01", vec![mysql_access()]);
        let err = block_on(env.commands().dispatch(MoveServerToGroup {
            server_id: web.id().to_string(),
            group_id: Some(ServerGroupId::new().to_string()),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
    }
}
