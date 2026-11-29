//! `AddAccess`: a new protocol for an existing server.

use std::sync::Arc;

use arka_domain::shared::ServerId;
use async_trait::async_trait;

use super::inputs::AccessInput;
use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::{Clock, SecretStore, ServerRepository};
use crate::support::{load_server, parse_id, store_secrets};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct AddAccess {
    pub server_id: String,
    pub access: AccessInput,
}

impl Command for AddAccess {
    type Output = ();
    const NAME: &'static str = "AddAccess";
    /// It calls the keychain, which may block for a long time (macOS can ask the user):
    /// a transaction would hold the only write connection meanwhile and make every other
    /// writer (e.g. a running backup) time out. It saves one aggregate, atomically with its
    /// events, and the repository guards concurrency (unique name / version).
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        self.access.check()
    }
}

pub struct AddAccessHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
}

impl AddAccessHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            secrets: ctx.secrets.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<AddAccess> for AddAccessHandler {
    async fn handle(&self, cmd: AddAccess) -> Result<(), AppError> {
        let id: ServerId = parse_id(&cmd.server_id)?;
        let mut server = load_server(&*self.servers, id).await?;
        let draft = cmd.access.build(id, None)?;
        server.add_access(draft.access, self.clock.now())?;
        store_secrets(&*self.secrets, &draft.secrets).await?;
        self.servers.save(&mut server).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::{Access, AccessKind};
    use futures::executor::block_on;

    use super::*;
    use crate::commands::inputs::SshAuthInput;
    use crate::testing::{TestEnv, mysql_access};

    fn sftp() -> AccessInput {
        AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: SshAuthInput::Password {
                password: Some("pw".into()),
            },
        }
    }

    #[test]
    fn adds_access_and_secret() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access()]);
        let cmd = AddAccess {
            server_id: server.id().to_string(),
            access: sftp(),
        };
        block_on(env.commands().dispatch(cmd)).unwrap();
        assert!(env.server(server.id()).has_access(AccessKind::Sftp));
        assert_eq!(env.secrets.len(), 1);
        assert_eq!(env.events_named("AccessAdded"), 1);
    }

    #[test]
    fn duplicate_protocol_is_rejected() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![Access::local()]);
        let cmd = AddAccess {
            server_id: server.id().to_string(),
            access: AccessInput::Local { folder: None },
        };
        let err = block_on(env.commands().dispatch(cmd)).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.duplicateAccess");
    }
}
