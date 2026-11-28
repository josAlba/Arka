//! `ContainerMapReader` over the read models of the tab.

use arka_application::containers::dto::DockerViaDto;
use arka_application::containers::ports::{
    ContainerHistoryRow, ContainerMapReader, ContainerServerRow,
};
use arka_application::dto::ActivityLevel;
use arka_application::ports::RepoError;
use arka_domain::containers::ObservedContainer;
use arka_domain::inventory::MonitoringMode;
use arka_domain::shared::ServerId;
use async_trait::async_trait;

use super::model::{ContainerJson, ReachabilityJson};
use crate::persistence::Database;
use crate::persistence::codec::{corrupt, db_err, from_json, parse, parse_opt_ts, parse_ts, valid};
use crate::persistence::tx::read;

/// SQLite implementation of [`ContainerMapReader`].
#[derive(Debug, Clone)]
pub struct SqliteContainerMapReader {
    db: Database,
}

impl SqliteContainerMapReader {
    #[must_use]
    pub const fn new(db: Database) -> Self {
        Self { db }
    }
}

fn via(raw: &str) -> Result<DockerViaDto, RepoError> {
    Ok(match raw {
        "ssh" => DockerViaDto::Ssh,
        "sftp" => DockerViaDto::Sftp,
        "local" => DockerViaDto::Local,
        other => return Err(corrupt(format!("unknown docker transport '{other}'"))),
    })
}

fn level(raw: &str) -> ActivityLevel {
    match raw {
        "error" => ActivityLevel::Error,
        "warn" => ActivityLevel::Warn,
        _ => ActivityLevel::Info,
    }
}

#[async_trait]
impl ContainerMapReader for SqliteContainerMapReader {
    async fn servers(&self) -> Result<Vec<ContainerServerRow>, RepoError> {
        let rows: Vec<(String, String, String, String, Option<String>)> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT server_id, monitoring, via, reachability_json, observed_at
                     FROM rm_container_servers",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(id, mode, transport, reachability, observed_at)| {
                Ok(ContainerServerRow {
                    server_id: parse(&id)?,
                    monitoring: valid(MonitoringMode::parse(&mode))?,
                    via: via(&transport)?,
                    reachability: from_json::<ReachabilityJson>(&reachability)?.into_domain()?,
                    observed_at: parse_opt_ts(observed_at.as_deref())?,
                })
            })
            .collect()
    }

    async fn containers(&self) -> Result<Vec<(ServerId, ObservedContainer)>, RepoError> {
        let rows: Vec<(String, String)> = read(&self.db, |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT server_id, data_json FROM rm_container_map ORDER BY server_id, name",
                )
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(server, data)| {
                Ok((
                    parse(&server)?,
                    from_json::<ContainerJson>(&data)?.into_domain()?,
                ))
            })
            .collect()
    }

    async fn history(
        &self,
        server: ServerId,
        name: &str,
        limit: u32,
    ) -> Result<Vec<ContainerHistoryRow>, RepoError> {
        let server = server.to_string();
        let name = name.to_owned();
        let rows: Vec<(String, String, String)> = read(&self.db, move |c| {
            Box::pin(async move {
                sqlx::query_as(
                    "SELECT ts, level, message FROM rm_container_history
                     WHERE server_id = ? AND container_name = ? ORDER BY id DESC LIMIT ?",
                )
                .bind(server)
                .bind(name)
                .bind(i64::from(limit))
                .fetch_all(&mut *c)
                .await
                .map_err(db_err)
            })
        })
        .await?;
        rows.into_iter()
            .map(|(at, lvl, message)| {
                Ok(ContainerHistoryRow {
                    ts: parse_ts(&at)?,
                    level: level(&lvl),
                    message,
                })
            })
            .collect()
    }
}
