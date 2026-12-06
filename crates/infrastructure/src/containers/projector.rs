//! `ContainerMapProjector`: the read models of the Containers tab (`rm_container_servers`,
//! `rm_container_map`, `rm_container_history`), refreshed from the write tables
//! (`servers`, `container_inventories`) whenever an event names a server; the history of
//! each container comes from its transitions.

use arka_application::containers::dto::DockerViaDto;
use arka_application::containers::ports::ContainerInventoryRepository;
use arka_application::ports::{RepoError, ServerRepository};
use arka_application::projections::Projector;
use arka_domain::DomainEvent;
use arka_domain::containers::DockerReachability;
use arka_domain::inventory::{Access, AccessKind, DockerTransport};
use arka_domain::shared::ServerId;
use arka_time::Timestamp;
use async_trait::async_trait;

use super::activity::describe;
use super::model::{ContainerJson, ReachabilityJson};
use super::repos::SqliteContainerInventoryRepository;
use crate::persistence::codec::{db_err, to_json, ts};
use crate::persistence::tx::write;
use crate::persistence::{Database, RebuildableProjector, SqliteServerRepository};

const NAME: &str = "containers";

pub(crate) const fn via_str(via: DockerViaDto) -> &'static str {
    match via {
        DockerViaDto::Ssh => "ssh",
        DockerViaDto::Sftp => "sftp",
        DockerViaDto::Local => "local",
    }
}

/// Keeps the read models of the tab (see the module docs).
#[derive(Debug, Clone)]
pub struct ContainerMapProjector {
    db: Database,
    servers: SqliteServerRepository,
    inventories: SqliteContainerInventoryRepository,
}

impl ContainerMapProjector {
    #[must_use]
    pub fn new(db: Database) -> Self {
        Self {
            servers: SqliteServerRepository::new(db.clone()),
            inventories: SqliteContainerInventoryRepository::new(db.clone()),
            db,
        }
    }

    /// `history`: `(container, level, message, ts)` of a transition.
    async fn refresh(
        &self,
        server_id: ServerId,
        history: Option<(String, String, String, String)>,
    ) -> Result<(), RepoError> {
        // Reads first (they join the transaction of the runner), then one write.
        let server = self.servers.get(server_id).await?;
        let docker = server
            .as_ref()
            .and_then(|s| match s.access(AccessKind::Docker) {
                Some(Access::Docker {
                    transport,
                    monitoring,
                }) => Some((
                    match transport {
                        DockerTransport::Ssh { .. } => DockerViaDto::Ssh,
                        DockerTransport::SftpCredentials { .. } => DockerViaDto::Sftp,
                        DockerTransport::Local { .. } => DockerViaDto::Local,
                    },
                    *monitoring,
                )),
                _ => None,
            });
        let inventory = self.inventories.get(server_id).await?;
        let id = server_id.to_string();
        let row = match &docker {
            Some((via, mode)) => {
                let reachability = inventory
                    .as_ref()
                    .map_or(DockerReachability::Unknown, |i| i.reachability().clone());
                let containers = inventory
                    .as_ref()
                    .map(|i| {
                        i.containers()
                            .iter()
                            .map(|c| {
                                Ok((
                                    c.id.to_string(),
                                    c.name.to_string(),
                                    c.project.as_ref().map(ToString::to_string),
                                    c.image.to_string(),
                                    c.state.as_str(),
                                    c.health.as_str(),
                                    to_json(&ContainerJson::from(c))?,
                                    ts(c.changed_at),
                                ))
                            })
                            .collect::<Result<Vec<_>, RepoError>>()
                    })
                    .transpose()?
                    .unwrap_or_default();
                Some((
                    via_str(*via),
                    mode.as_str(),
                    to_json(&ReachabilityJson::from(&reachability))?,
                    inventory.as_ref().and_then(|i| i.observed_at()).map(ts),
                    containers,
                ))
            }
            None => None,
        };
        let now = ts(Timestamp::now());
        write(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query("DELETE FROM rm_container_map WHERE server_id = ?")
                    .bind(&id)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                let Some((via, mode, reachability, observed_at, containers)) = row else {
                    // No Docker access anymore (or the server was removed).
                    for table in ["rm_container_servers", "rm_container_history"] {
                        sqlx::query(sqlx::AssertSqlSafe(format!(
                            "DELETE FROM {table} WHERE server_id = ?"
                        )))
                        .bind(&id)
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                    }
                    return Ok(());
                };
                sqlx::query(
                    "INSERT INTO rm_container_servers (server_id, monitoring, via,
                        reachability_json, observed_at, updated_at)
                     VALUES (?, ?, ?, ?, ?, ?)
                     ON CONFLICT (server_id) DO UPDATE SET monitoring = excluded.monitoring,
                        via = excluded.via, reachability_json = excluded.reachability_json,
                        observed_at = excluded.observed_at, updated_at = excluded.updated_at",
                )
                .bind(&id)
                .bind(mode)
                .bind(via)
                .bind(&reachability)
                .bind(&observed_at)
                .bind(&now)
                .execute(&mut *c)
                .await
                .map_err(db_err)?;
                for (cid, name, project, image, state, health, data, changed) in containers {
                    sqlx::query(
                        "INSERT INTO rm_container_map (server_id, container_id, name, project,
                            image, state, health, data_json, last_changed_at)
                         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(cid)
                    .bind(name)
                    .bind(project)
                    .bind(image)
                    .bind(state)
                    .bind(health)
                    .bind(data)
                    .bind(changed)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                }
                if let Some((container, level, message, at)) = history {
                    sqlx::query(
                        "INSERT INTO rm_container_history (server_id, container_name, ts, level,
                            message) VALUES (?, ?, ?, ?, ?)",
                    )
                    .bind(&id)
                    .bind(container)
                    .bind(at)
                    .bind(level)
                    .bind(message)
                    .execute(&mut *c)
                    .await
                    .map_err(db_err)?;
                }
                Ok(())
            })
        })
        .await
    }
}

pub(crate) const fn level_str(level: arka_application::dto::ActivityLevel) -> &'static str {
    match level {
        arka_application::dto::ActivityLevel::Info => "info",
        arka_application::dto::ActivityLevel::Warn => "warn",
        arka_application::dto::ActivityLevel::Error => "error",
    }
}

#[async_trait]
impl Projector for ContainerMapProjector {
    fn name(&self) -> &'static str {
        NAME
    }

    async fn handle(&self, event: &DomainEvent) -> Result<(), RepoError> {
        use DomainEvent as E;
        let (server_id, history) = match event {
            E::Containers(e) => {
                let Some(server_id) = e.server_id() else {
                    // Groups: membership is resolved by the queries.
                    return Ok(());
                };
                let name = self
                    .servers
                    .get(server_id)
                    .await?
                    .map(|s| s.name().to_string());
                let at = ts(e.occurred_at());
                let history = describe(e, name.as_deref()).and_then(|entry| {
                    entry
                        .container
                        .map(|c| (c, level_str(entry.level).to_owned(), entry.message, at))
                });
                (server_id, history)
            }
            E::ServerRegistered { server_id, .. }
            | E::ServerUpdated { server_id, .. }
            | E::AccessAdded { server_id, .. }
            | E::AccessRemoved { server_id, .. }
            | E::ServerRemoved { server_id, .. } => (*server_id, None),
            _ => return Ok(()),
        };
        self.refresh(server_id, history).await
    }
}

#[async_trait]
impl RebuildableProjector for ContainerMapProjector {
    async fn reset(&self) -> Result<(), RepoError> {
        write(&self.db, |c| {
            Box::pin(async move {
                for table in [
                    "rm_container_servers",
                    "rm_container_map",
                    "rm_container_history",
                ] {
                    sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
                        .execute(&mut *c)
                        .await
                        .map_err(db_err)?;
                }
                Ok(())
            })
        })
        .await
    }
}
