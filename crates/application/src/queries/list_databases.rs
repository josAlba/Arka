//! `ListDatabases`: the Bases de datos tab (SDD §14.4). Every database access of every server
//! (MySQL/MariaDB and PostgreSQL) and every database a backup task copies (also those inside a
//! container, RF-33), each with the tasks that cover it. Read models only: the live list of the
//! databases of an access, with their sizes, is `BrowseSource` (one connection per access).

use std::collections::HashMap;
use std::sync::Arc;

use arka_domain::inventory::AccessKind;
use arka_domain::tasks::{ContainerDbEngine, Source};
use async_trait::async_trait;

use super::nodes::plan_summary;
use crate::bus::{Query, QueryHandler};
use crate::context::{AppContext, FireCalendar};
use crate::dto::{AccessKindDto, DbEngine, PlanSummaryDto};
use crate::error::AppError;
use crate::ports::{Clock, PlanRepository, SchematicReader, ServerRepository};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct ListDatabases {}

/// A database access of a server: where the live list of its databases comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DatabaseAccessDto {
    pub server_id: String,
    pub access: AccessKindDto,
    pub engine: DbEngine,
    /// The version its tasks last saw (`rm_resources`), if any.
    pub engine_version: Option<String>,
    /// Reached through an SSH tunnel.
    pub tunnel: bool,
}

/// A database some task copies, with those tasks (their state, last and next copy).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CoveredDatabaseDto {
    pub server_id: String,
    /// `mysql` / `postgres`, or `docker` for a database inside a container.
    pub access: AccessKindDto,
    pub engine: DbEngine,
    pub database: String,
    /// The container (RF-33), with `access: docker`.
    pub container: Option<String>,
    pub plans: Vec<PlanSummaryDto>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DatabaseListDto {
    pub accesses: Vec<DatabaseAccessDto>,
    pub covered: Vec<CoveredDatabaseDto>,
}

impl Query for ListDatabases {
    type Output = DatabaseListDto;
    const NAME: &'static str = "ListDatabases";

    fn validate(&self) -> Result<(), AppError> {
        Ok(())
    }
}

pub struct ListDatabasesHandler {
    servers: Arc<dyn ServerRepository>,
    plans: Arc<dyn PlanRepository>,
    reader: Arc<dyn SchematicReader>,
    clock: Arc<dyn Clock>,
    calendar: Arc<dyn FireCalendar>,
}

impl ListDatabasesHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            plans: ctx.plans.clone(),
            reader: ctx.schematic.clone(),
            clock: ctx.clock.clone(),
            calendar: ctx.calendar.clone(),
        }
    }
}

const fn engine_of(access: AccessKind) -> Option<DbEngine> {
    match access {
        AccessKind::MySql => Some(DbEngine::Mysql),
        AccessKind::Postgres => Some(DbEngine::Postgres),
        _ => None,
    }
}

#[async_trait]
impl QueryHandler<ListDatabases> for ListDatabasesHandler {
    async fn handle(&self, _query: ListDatabases) -> Result<DatabaseListDto, AppError> {
        let now = self.clock.now();
        let server_rows: HashMap<_, _> = self
            .reader
            .servers()
            .await?
            .into_iter()
            .map(|s| (s.id, s))
            .collect();
        let resources: HashMap<_, _> = self
            .reader
            .resources()
            .await?
            .into_iter()
            .map(|r| (r.plan_id, r))
            .collect();
        let mut accesses = Vec::new();
        for server in self.servers.list().await? {
            for access in server.accesses() {
                let Some(engine) = engine_of(access.kind()) else {
                    continue;
                };
                // The version its tasks saw last (the newest row that has one).
                let engine_version = resources
                    .values()
                    .filter(|r| r.server_id == server.id() && r.access == access.kind())
                    .find_map(|r| r.engine_version.clone());
                accesses.push(DatabaseAccessDto {
                    server_id: server.id().to_string(),
                    access: access.kind().into(),
                    engine,
                    engine_version,
                    tunnel: access.tunnel().is_some(),
                });
            }
        }
        let mut covered: Vec<CoveredDatabaseDto> = Vec::new();
        for plan in self.plans.list().await? {
            let Source::Database {
                access,
                database,
                container,
                ..
            } = plan.source()
            else {
                continue;
            };
            let engine = match container {
                Some(c) => match c.engine() {
                    ContainerDbEngine::MySql => DbEngine::Mysql,
                    ContainerDbEngine::Postgres => DbEngine::Postgres,
                },
                None => match engine_of(*access) {
                    Some(e) => e,
                    None => continue,
                },
            };
            let Some(row) = resources.get(&plan.id()) else {
                continue;
            };
            let summary = plan_summary(row, server_rows.get(&row.server_id), &*self.calendar, now);
            let server_id = plan.server_id().to_string();
            let container = container.as_ref().map(|c| c.name().as_str().to_owned());
            let access: AccessKindDto = (*access).into();
            match covered.iter_mut().find(|c| {
                c.server_id == server_id
                    && c.access == access
                    && c.database == database.as_str()
                    && c.container == container
            }) {
                Some(entry) => entry.plans.push(summary),
                None => covered.push(CoveredDatabaseDto {
                    server_id,
                    access,
                    engine,
                    database: database.as_str().to_owned(),
                    container,
                    plans: vec![summary],
                }),
            }
        }
        for c in &mut covered {
            c.plans.sort_by(|a, b| a.name.cmp(&b.name));
        }
        covered.sort_by(|a, b| (&a.server_id, &a.database).cmp(&(&b.server_id, &b.database)));
        Ok(DatabaseListDto { accesses, covered })
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::ServerHealth;
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access, resource_row, server_row, sftp_access};

    #[test]
    fn lists_the_database_accesses_and_what_each_task_covers() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        let plan = env.seed_db_plan(&server, "shop");
        let mut row = server_row("web-01", ServerHealth::Online);
        row.id = server.id();
        let mut resource = resource_row(&row, "shop");
        resource.plan_id = plan.id();
        resource.access = AccessKind::MySql;
        resource.engine_version = Some("8.4.3".into());
        env.reader.set(vec![row], vec![resource]);

        let list = block_on(env.queries().ask(ListDatabases {})).unwrap();
        assert_eq!(list.accesses.len(), 1, "SFTP is not a database access");
        assert_eq!(list.accesses[0].engine, DbEngine::Mysql);
        assert_eq!(list.accesses[0].engine_version.as_deref(), Some("8.4.3"));
        assert!(!list.accesses[0].tunnel);
        assert_eq!(list.covered.len(), 1);
        assert_eq!(list.covered[0].database, "shop");
        assert_eq!(list.covered[0].plans[0].id, plan.id().to_string());
        assert_eq!(list.covered[0].container, None);
    }
}
