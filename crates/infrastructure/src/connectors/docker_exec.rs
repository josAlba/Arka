//! Databases inside Docker containers (RF-33) over `arka_engines::docker::db_exec`: the Docker
//! access of the server (SSH login, or the SFTP one, only to a confirmed host key) and the
//! container of the source ([`ResolvedAccess::container`]) with the login given by the user.
//! `DatabaseDumper` (`mysqldump` / `mariadb-dump` / `pg_dump` inside the container) and
//! `DatabaseRestorer` (`mysql` / `mariadb` / `psql` inside the container).

use arka_application::dto::DbEngine;
use arka_application::dto::TableKind;
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, DatabaseCreation, DatabaseDumper, DatabaseInfo,
    DatabaseRestorer, DbCatalog, DbRestoreStats, DumpStats, ResolvedAccess, TableDumpDetail,
    TableDumpStats, TableInfo, Transfer, TransferContext,
};
use arka_domain::inventory::AccessKind;
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::ByteSize;
use arka_domain::tasks::{ContainerDbEngine, DbName, TableFilter, TableSelection};
use arka_engines::docker::db_exec::{self, DbDumpOptions, DbExecEngine, DbExecTarget};
use async_trait::async_trait;
use futures::io::{AsyncRead, AsyncWrite};

use super::compat::{FuturesRead, FuturesWrite};
use super::errors::map_engine_error;
use crate::containers::{HostKeys, docker_target};

/// `DatabaseDumper` + `DatabaseRestorer` of databases in containers ([`AccessKind::Docker`]).
#[derive(Debug, Clone, Copy, Default)]
pub struct DockerExecConnector;

impl DockerExecConnector {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

fn invalid(message: impl Into<String>) -> ConnectorError {
    ConnectorError::new(ConnectorErrorKind::InvalidInput, message)
}

/// Where the database is: the engine of the access and the container of the source.
fn exec_target(conn: &ResolvedAccess) -> Result<DbExecTarget, ConnectorError> {
    let container = conn
        .container()
        .ok_or_else(|| invalid("the Docker access has no database container"))?;
    let password = conn
        .secret(container.secret())
        .cloned()
        .ok_or_else(|| invalid(format!("secret {} was not resolved", container.secret())))?;
    Ok(DbExecTarget {
        docker: docker_target(conn, HostKeys::RequireTrusted)?,
        container: container.name().to_string(),
        engine: match container.engine() {
            ContainerDbEngine::MySql => DbExecEngine::MySql,
            ContainerDbEngine::Postgres => DbExecEngine::Postgres,
        },
        user: container.user().as_str().to_owned(),
        password,
    })
}

const fn engine_dto(engine: DbExecEngine) -> DbEngine {
    match engine {
        DbExecEngine::MySql => DbEngine::Mysql,
        DbExecEngine::Postgres => DbEngine::Postgres,
    }
}

async fn server_version(target: &DbExecTarget) -> String {
    let sql = match target.engine {
        DbExecEngine::MySql => "SELECT VERSION()",
        DbExecEngine::Postgres => "SHOW server_version",
    };
    db_exec::query(target, None, sql)
        .await
        .ok()
        .and_then(|rows| rows.into_iter().next())
        .unwrap_or_default()
}

#[async_trait]
impl DatabaseDumper for DockerExecConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Docker
    }

    async fn list_databases(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<Vec<DatabaseInfo>, ConnectorError> {
        let target = exec_target(conn)?;
        Ok(db_exec::list_databases(&target)
            .await
            .map_err(map_engine_error)?
            .into_iter()
            .map(|d| DatabaseInfo {
                name: d.name,
                size: d.size.map(ByteSize::new),
                tables: None,
            })
            .collect())
    }

    async fn inspect(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<DbCatalog, ConnectorError> {
        let target = exec_target(conn)?;
        let tables = db_exec::tables(&target, db.as_str())
            .await
            .map_err(map_engine_error)?;
        Ok(DbCatalog {
            engine: engine_dto(target.engine),
            server_version: server_version(&target).await,
            tables: tables
                .into_iter()
                .map(|name| TableInfo {
                    name,
                    kind: TableKind::Table,
                    rows: None,
                    size: ByteSize::new(0),
                })
                .collect(),
        })
    }

    async fn estimate(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        _selection: &TableSelection,
    ) -> Result<ByteSize, ConnectorError> {
        let target = exec_target(conn)?;
        db_exec::estimate(&target, db.as_str())
            .await
            .map(ByteSize::new)
            .map_err(map_engine_error)
    }

    async fn dump(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        selection: &TableSelection,
        out: &mut (dyn AsyncWrite + Unpin + Send),
        ctx: &TransferContext,
    ) -> Result<DumpStats, ConnectorError> {
        ctx.check()?;
        let target = exec_target(conn)?;
        let version = server_version(&target).await;
        let opts = DbDumpOptions {
            tables: match selection.tables() {
                TableFilter::All => None,
                TableFilter::Only(list) => Some(list.iter().map(ToString::to_string).collect()),
            },
            exclude_data: selection
                .exclude_data()
                .iter()
                .map(ToString::to_string)
                .collect(),
        };
        let mut writer = FuturesWrite(out);
        let progress = |bytes: u64| {
            ctx.report(Transfer {
                bytes,
                items: 0,
                current_item: None,
            });
        };
        let stats = db_exec::dump(
            &target,
            db.as_str(),
            &opts,
            &mut writer,
            &progress,
            &ctx.cancel,
        )
        .await
        .map_err(map_engine_error)?;
        Ok(DumpStats {
            engine: engine_dto(target.engine),
            server_version: version,
            tables: u32::try_from(stats.tables.len()).unwrap_or(u32::MAX),
            rows: stats.tables.iter().map(|t| t.rows).sum(),
            bytes: stats.bytes,
            per_table: stats
                .tables
                .into_iter()
                .map(|t| TableDumpStats {
                    detail: TableDumpDetail::default(),
                    name: t.name,
                    rows: t.rows,
                    bytes: t.bytes,
                })
                .collect(),
            objects: Vec::new(),
            warnings: Vec::new(),
        })
    }
}

#[async_trait]
impl DatabaseRestorer for DockerExecConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Docker
    }

    async fn database_exists(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError> {
        let target = exec_target(conn)?;
        db_exec::database_exists(&target, db.as_str())
            .await
            .map_err(map_engine_error)
    }

    async fn restore_tracked(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        mode: &DbRestoreMode,
        tables: &TableFilter,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        ctx: &TransferContext,
        created: &DatabaseCreation,
    ) -> Result<DbRestoreStats, ConnectorError> {
        ctx.check()?;
        if !matches!(tables, TableFilter::All) {
            return Err(ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                "a database in a container is restored whole (every table)",
            ));
        }
        let target = exec_target(conn)?;
        let mut reader = FuturesRead(sql);
        let progress = |bytes: u64| {
            ctx.report(Transfer {
                bytes,
                items: 0,
                current_item: None,
            });
        };
        let bytes = db_exec::restore(
            &target,
            db.as_str(),
            !mode.replaces(),
            &mut reader,
            &progress,
            &ctx.cancel,
            created.flag(),
        )
        .await
        .map_err(map_engine_error)?;
        let tables = db_exec::tables(&target, db.as_str())
            .await
            .map_err(map_engine_error)?;
        Ok(DbRestoreStats {
            statements: 0,
            bytes,
            tables,
            warnings: Vec::new(),
        })
    }

    async fn count_rows(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        let target = exec_target(conn)?;
        db_exec::count_rows(&target, db.as_str(), tables)
            .await
            .map_err(map_engine_error)
    }

    async fn drop_database(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<(), ConnectorError> {
        let target = exec_target(conn)?;
        db_exec::drop_database(&target, db.as_str())
            .await
            .map_err(map_engine_error)
    }
}
