//! `ListContainerDatabases` (RF-33): the databases of a container through `docker exec`,
//! with the login typed by the user (a test of the credentials: nothing is stored, the
//! environment of the container is never read). A live query, like `BrowseSource`.

use std::sync::Arc;

use arka_domain::containers::ContainerName;
use arka_domain::inventory::{AccessKind, Username};
use arka_domain::shared::ServerId;
use arka_domain::tasks::{ContainerDbEngine, DbContainer};
use async_trait::async_trait;
use secrecy::SecretString;

use crate::bus::{Query, QueryHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{ContainerDatabaseDto, ContainerDbEngineDto};
use crate::containers::support::{container_db_secret, docker_access};
use crate::error::AppError;
use crate::ports::{ConnectorRegistry, SecretStore, ServerRepository};
use crate::support::{load_server, parse_id};

#[derive(Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListContainerDatabases {
    pub server_id: String,
    pub container_name: String,
    pub engine: ContainerDbEngineDto,
    pub user: String,
    #[cfg_attr(feature = "ipc", specta(type = String))]
    pub password: SecretString,
}

impl std::fmt::Debug for ListContainerDatabases {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListContainerDatabases")
            .field("server_id", &self.server_id)
            .field("container_name", &self.container_name)
            .field("engine", &self.engine)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

impl Query for ListContainerDatabases {
    type Output = Vec<ContainerDatabaseDto>;
    const NAME: &'static str = "ListContainerDatabases";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        ContainerName::new(&self.container_name)?;
        Username::new(&self.user)?;
        Ok(())
    }
}

pub struct ListContainerDatabasesHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    connectors: Arc<ConnectorRegistry>,
}

impl ListContainerDatabasesHandler {
    #[must_use]
    pub fn new(ctx: &ContainersContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            secrets: ctx.secrets.clone(),
            connectors: ctx.connectors.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<ListContainerDatabases> for ListContainerDatabasesHandler {
    async fn handle(
        &self,
        q: ListContainerDatabases,
    ) -> Result<Vec<ContainerDatabaseDto>, AppError> {
        let server = load_server(&*self.servers, parse_id(&q.server_id)?).await?;
        let name = ContainerName::new(&q.container_name)?;
        let container = DbContainer::new(
            name.clone(),
            ContainerDbEngine::from(q.engine),
            Username::new(&q.user)?,
            container_db_secret(server.id(), &name)?,
        );
        let conn = docker_access(&*self.secrets, &server)
            .await?
            .with_container(container, q.password);
        let dumper = self.connectors.dumper(AccessKind::Docker)?;
        Ok(dumper
            .list_databases(&conn)
            .await?
            .into_iter()
            .map(|d| ContainerDatabaseDto {
                name: d.name,
                size_bytes: d.size.map(|s| s.bytes()),
            })
            .collect())
    }
}
