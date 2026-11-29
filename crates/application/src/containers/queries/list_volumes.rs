//! `ListDockerVolumes` (RF-58): the volumes of the Docker engine of a server, their mount
//! point and the containers that mount them, for the task wizard. A live query, like
//! `BrowseSource`: it opens its own connection (the read-only allowlist) whatever the
//! monitoring mode, because the user asked for it.

use std::sync::Arc;

use arka_domain::shared::ServerId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::containers::ContainersContext;
use crate::containers::dto::{DockerVolumeDto, VolumeUserDto};
use crate::containers::support::docker_access;
use crate::error::AppError;
use crate::ports::{ConnectorRegistry, SecretStore, ServerRepository};
use crate::support::{load_server, parse_id};

#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListDockerVolumes {
    pub server_id: String,
}

impl Query for ListDockerVolumes {
    type Output = Vec<DockerVolumeDto>;
    const NAME: &'static str = "ListDockerVolumes";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        Ok(())
    }
}

pub struct ListDockerVolumesHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    connectors: Arc<ConnectorRegistry>,
}

impl ListDockerVolumesHandler {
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
impl QueryHandler<ListDockerVolumes> for ListDockerVolumesHandler {
    async fn handle(&self, q: ListDockerVolumes) -> Result<Vec<DockerVolumeDto>, AppError> {
        let server = load_server(&*self.servers, parse_id(&q.server_id)?).await?;
        let conn = docker_access(&*self.secrets, &server).await?;
        let volumes = self.connectors.docker_volumes()?;
        Ok(volumes
            .list(&conn)
            .await?
            .into_iter()
            .map(|v| DockerVolumeDto {
                name: v.name,
                driver: v.driver,
                mountpoint: v.mountpoint,
                users: v
                    .users
                    .into_iter()
                    .map(|u| VolumeUserDto {
                        running: u.is_running(),
                        name: u.name,
                    })
                    .collect(),
            })
            .collect())
    }
}
