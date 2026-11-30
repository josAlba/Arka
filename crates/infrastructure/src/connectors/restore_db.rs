//! `DatabaseRestorer` for MySQL / MariaDB over `arka_engines::mysql_restore` (SDD §11.5).

use arka_application::ports::{
    ConnectorError, DatabaseCreation, DatabaseRestorer, DbRestoreStats, ResolvedAccess,
    TransferContext,
};
use arka_domain::inventory::AccessKind;
use arka_domain::restore::DbRestoreMode;
use arka_domain::tasks::{DbName, TableFilter};
use arka_engines::mysql_restore::{self, RestoreMode, RestoreOptions};
use async_trait::async_trait;
use futures::io::AsyncRead;

use super::MySqlConnector;
use super::compat::FuturesRead;
use super::errors::{TransferSink, map_engine_error};
use super::mysql::{session, with_timeout};
use super::sftp::HostKeyPolicy;

#[async_trait]
impl DatabaseRestorer for MySqlConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::MySql
    }

    async fn database_exists(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<bool, ConnectorError> {
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        with_timeout(conn.connect_timeout, "mysql", async {
            mysql_restore::database_exists(&info, db.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await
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
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        let opts = RestoreOptions {
            mode: if mode.replaces() {
                RestoreMode::ReplaceExisting
            } else {
                RestoreMode::CreateNew
            },
            tables: match tables {
                TableFilter::All => None,
                TableFilter::Only(list) => Some(list.iter().map(ToString::to_string).collect()),
            },
        };
        let stats = mysql_restore::restore(
            &info,
            db.as_str(),
            &opts,
            FuturesRead(sql),
            &TransferSink(ctx),
            &ctx.cancel,
            created.flag(),
        )
        .await
        .map_err(map_engine_error)?;
        Ok(DbRestoreStats {
            statements: stats.statements,
            bytes: stats.bytes,
            tables: stats.tables,
            warnings: stats.warnings,
        })
    }

    async fn count_rows(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
        tables: &[String],
    ) -> Result<Vec<(String, u64)>, ConnectorError> {
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        mysql_restore::count_rows(&info, db.as_str(), tables)
            .await
            .map_err(map_engine_error)
    }

    async fn drop_database(
        &self,
        conn: &ResolvedAccess,
        db: &DbName,
    ) -> Result<(), ConnectorError> {
        let (info, _tunnel) = session(conn, HostKeyPolicy::RequireTrusted).await?;
        with_timeout(conn.connect_timeout, "mysql", async {
            mysql_restore::drop_database(&info, db.as_str())
                .await
                .map_err(map_engine_error)
        })
        .await
    }
}
