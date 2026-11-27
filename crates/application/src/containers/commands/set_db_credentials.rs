//! `SetContainerDbCredentials` (RF-33): the password of the database login of a container
//! goes to the keychain (the user and the engine are stored with the task). Arka never
//! reads the environment of the container to find it.

use std::sync::Arc;

use arka_domain::containers::ContainerName;
use arka_domain::inventory::Username;
use arka_domain::shared::ServerId;
use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Command, CommandHandler};
use crate::containers::ContainersContext;
use crate::containers::support::container_db_secret;
use crate::error::AppError;
use crate::ports::{SecretStore, ServerRepository};
use crate::support::{load_server, parse_id};

#[derive(Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SetContainerDbCredentials {
    pub server_id: String,
    pub container_name: String,
    pub user: String,
    #[cfg_attr(feature = "ipc", specta(type = String))]
    pub password: SecretString,
}

impl std::fmt::Debug for SetContainerDbCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SetContainerDbCredentials")
            .field("server_id", &self.server_id)
            .field("container_name", &self.container_name)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl Command for SetContainerDbCredentials {
    type Output = ();
    const NAME: &'static str = "SetContainerDbCredentials";
    /// The keychain is not part of the database transaction.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        ContainerName::new(&self.container_name)?;
        Username::new(&self.user)?;
        Ok(())
    }
}

pub struct SetContainerDbCredentialsHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
}

impl SetContainerDbCredentialsHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            secrets: ctx.secrets.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<SetContainerDbCredentials> for SetContainerDbCredentialsHandler {
    async fn handle(&self, cmd: SetContainerDbCredentials) -> Result<(), AppError> {
        let server = load_server(&*self.servers, parse_id(&cmd.server_id)?).await?;
        if !server.has_access(arka_domain::inventory::AccessKind::Docker) {
            return Err(arka_domain::DomainError::AccessNotFound("docker").into());
        }
        let name = ContainerName::new(&cmd.container_name)?;
        let reference = container_db_secret(server.id(), &name)?;
        self.secrets.put(&reference, &cmd.password).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::containers::testing::ContainersEnv;

    #[test]
    fn the_password_goes_to_the_keychain_only() {
        let env = ContainersEnv::new();
        let server = env.seed_inventory("web-01", &[("shop-db", None)]);
        block_on(env.commands().dispatch(SetContainerDbCredentials {
            server_id: server.to_string(),
            container_name: "shop-db".into(),
            user: "root".into(),
            password: SecretString::from("hunter2".to_owned()),
        }))
        .unwrap();
        assert_eq!(
            env.secrets
                .get_sync(&format!("arka/{server}/container-db/shop-db"))
                .as_deref(),
            Some("hunter2")
        );
        let debug = format!(
            "{:?}",
            SetContainerDbCredentials {
                server_id: server.to_string(),
                container_name: "shop-db".into(),
                user: "root".into(),
                password: SecretString::from("hunter2".to_owned()),
            }
        );
        assert!(!debug.contains("hunter2"));
        let plain = env.seed_plain_server("files-01");
        assert!(
            block_on(env.commands().dispatch(SetContainerDbCredentials {
                server_id: plain.to_string(),
                container_name: "db".into(),
                user: "root".into(),
                password: SecretString::from("x".to_owned()),
            }))
            .is_err()
        );
    }
}
