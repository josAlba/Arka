//! `DockerVolumes` (RF-58): the volumes of a Docker access (read-only allowlist: `GET
//! /volumes`, `/volumes/{name}`, the containers that mount them) and pausing / resuming the
//! containers of a copied volume (actions allowlist: `POST /containers/{id}/pause|unpause`).
//! Each call opens its own connection, only to a trusted SSH host key.

use arka_application::ports::{
    ConnectorError, DockerVolumeInfo, DockerVolumes, ResolvedAccess, VolumeUserInfo,
};
use arka_engines::docker::{ContainerOp, DockerActionClient, DockerClient};
use async_trait::async_trait;

use super::probe::{HostKeys, engine_error, target};

/// The volumes of the Docker accesses.
#[derive(Debug, Clone, Copy, Default)]
pub struct DockerVolumeConnector;

impl DockerVolumeConnector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

fn users(list: Vec<arka_engines::docker::VolumeUser>) -> Vec<VolumeUserInfo> {
    list.into_iter()
        .map(|u| VolumeUserInfo {
            id: u.id,
            name: u.name,
            state: u.state,
        })
        .collect()
}

#[async_trait]
impl DockerVolumes for DockerVolumeConnector {
    async fn list(&self, conn: &ResolvedAccess) -> Result<Vec<DockerVolumeInfo>, ConnectorError> {
        let client = DockerClient::connect(&target(conn, HostKeys::RequireTrusted)?)
            .await
            .map_err(engine_error)?;
        let result = async {
            let volumes = client.volumes().await.map_err(engine_error)?;
            let mut out = Vec::with_capacity(volumes.len());
            for v in volumes {
                let users = users(client.volume_users(&v.name).await.map_err(engine_error)?);
                out.push(DockerVolumeInfo {
                    name: v.name,
                    driver: v.driver,
                    mountpoint: v.mountpoint,
                    users,
                });
            }
            Ok(out)
        }
        .await;
        client.close().await;
        result
    }

    async fn locate(
        &self,
        conn: &ResolvedAccess,
        name: &str,
    ) -> Result<DockerVolumeInfo, ConnectorError> {
        let client = DockerClient::connect(&target(conn, HostKeys::RequireTrusted)?)
            .await
            .map_err(engine_error)?;
        let result = async {
            let v = client.volume(name).await.map_err(engine_error)?;
            let users = users(client.volume_users(&v.name).await.map_err(engine_error)?);
            Ok(DockerVolumeInfo {
                name: v.name,
                driver: v.driver,
                mountpoint: v.mountpoint,
                users,
            })
        }
        .await;
        client.close().await;
        result
    }

    async fn set_paused(
        &self,
        conn: &ResolvedAccess,
        container_id: &str,
        paused: bool,
    ) -> Result<(), ConnectorError> {
        let client = DockerActionClient::connect(&target(conn, HostKeys::RequireTrusted)?)
            .await
            .map_err(engine_error)?;
        let op = if paused {
            ContainerOp::Pause
        } else {
            ContainerOp::Unpause
        };
        let result = client.act(op, container_id).await;
        client.close().await;
        result.map(|_| ()).map_err(engine_error)
    }
}
