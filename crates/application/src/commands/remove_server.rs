//! `RemoveServer`: only servers without plans; their secrets leave the keychain.

use std::sync::Arc;

use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{
    Clock, ImageRepository, PlanRepository, SecretStore, ServerRepository, secret_refs,
};
use crate::support::{forget_secrets, load_server, parse_id, release_image};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RemoveServer {
    pub server_id: String,
}

impl Command for RemoveServer {
    type Output = ();
    const NAME: &'static str = "RemoveServer";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id).map(drop)
    }
}

pub struct RemoveServerHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    secrets: Arc<dyn SecretStore>,
    images: Arc<dyn ImageRepository>,
    clock: Arc<dyn Clock>,
}

impl RemoveServerHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            secrets: ctx.secrets.clone(),
            images: ctx.images.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<RemoveServer> for RemoveServerHandler {
    async fn handle(&self, cmd: RemoveServer) -> Result<(), AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let mut server = load_server(&*self.servers, id).await?;
        let plans = self.plans.list_by_server(id).await?.len();
        server.remove(plans, self.clock.now())?;
        let refs: Vec<_> = server.accesses().iter().flat_map(secret_refs).collect();
        self.servers.delete(&mut server).await?;
        forget_secrets(&*self.secrets, &refs).await;
        release_image(&*self.images, server.appearance().image(), None).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn removes_server_without_plans() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        env.secrets.insert("arka/web-01/mysql", "pw");
        let cmd = RemoveServer {
            server_id: server.id().to_string(),
        };
        block_on(env.commands().dispatch(cmd)).unwrap();
        assert!(env.servers.get_sync(server.id()).is_none());
        assert_eq!(env.secrets.len(), 0);
        assert_eq!(env.events_named("ServerRemoved"), 1);
    }

    #[test]
    fn server_with_plans_cannot_be_removed() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        env.seed_db_plan(&server, "shop");
        let cmd = RemoveServer {
            server_id: server.id().to_string(),
        };
        let err = block_on(env.commands().dispatch(cmd)).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.serverHasPlans");
        assert!(env.servers.get_sync(server.id()).is_some());
    }
}
