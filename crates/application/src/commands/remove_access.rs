//! `RemoveAccess`: removes a protocol no plan uses; its secrets leave the keychain.

use std::sync::Arc;

use arka_domain::inventory::AccessKind;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::AccessKindDto;
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, SecretStore, ServerRepository, secret_refs};
use crate::support::{forget_secrets, load_server, parse_id};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RemoveAccess {
    pub server_id: String,
    pub kind: AccessKindDto,
}

impl Command for RemoveAccess {
    type Output = ();
    const NAME: &'static str = "RemoveAccess";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id).map(drop)
    }
}

pub struct RemoveAccessHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
}

impl RemoveAccessHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            secrets: ctx.secrets.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<RemoveAccess> for RemoveAccessHandler {
    async fn handle(&self, cmd: RemoveAccess) -> Result<(), AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let kind: AccessKind = cmd.kind.into();
        let mut server = load_server(&*self.servers, id).await?;
        let using = self
            .plans
            .list_by_server(id)
            .await?
            .iter()
            .filter(|p| p.source().access() == kind)
            .count();
        let mut refs = server.access(kind).map(secret_refs).unwrap_or_default();
        server.remove_access(kind, using, self.clock.now())?;
        // A shared password stays while the access it belongs to is there.
        refs.retain(|r| {
            !server
                .accesses()
                .iter()
                .any(|a| a.password_login().is_some_and(|(_, s)| s == r))
        });
        self.servers.save(&mut server).await?;
        forget_secrets(&*self.secrets, &refs).await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::Access;
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access};

    #[test]
    fn removes_unused_access_and_its_secret() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), Access::local()]);
        env.secrets.insert("arka/web-01/mysql", "pw");
        let cmd = RemoveAccess {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Mysql,
        };
        block_on(env.commands().dispatch(cmd)).unwrap();
        assert!(!env.server(server.id()).has_access(AccessKind::MySql));
        assert_eq!(env.secrets.len(), 0);
    }

    #[test]
    fn access_used_by_a_plan_cannot_be_removed() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), Access::local()]);
        env.seed_db_plan(&server, "shop");
        let cmd = RemoveAccess {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Mysql,
        };
        let err = block_on(env.commands().dispatch(cmd)).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessInUse");
    }

    #[test]
    fn missing_access_is_reported() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), Access::local()]);
        let cmd = RemoveAccess {
            server_id: server.id().to_string(),
            kind: AccessKindDto::Sftp,
        };
        let err = block_on(env.commands().dispatch(cmd)).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessNotFound");
    }
}
