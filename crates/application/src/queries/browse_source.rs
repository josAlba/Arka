//! `BrowseSource`: live exploration of a server (databases, tables, directories) for the
//! plan wizard. The only query that talks to connectors.

use std::sync::Arc;

use arka_domain::DomainError;
use arka_domain::inventory::AccessKind;
use arka_domain::shared::ServerId;
use arka_domain::tasks::{BackupOptions, DbName, RemotePath};
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::dto::{
    AccessKindDto, BrowseDto, DatabaseEntryDto, DirEntryDto, EntryKind, TableEntryDto, timestamp,
};
use crate::error::AppError;
use crate::ports::{ConnectorRegistry, SecretStore, ServerRepository};
use crate::support::{load_server, parse_id, resolve_access};

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct BrowseSource {
    pub server_id: String,
    pub access: AccessKindDto,
    /// Database accesses: `None` lists the databases, `Some` the tables of one.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub database: Option<String>,
    /// File accesses: the directory to list (default `/`).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub path: Option<String>,
    /// `local` / `sftp` accesses: the tables of this SQLite database file (ADR-007).
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub sqlite_file: Option<String>,
}

impl Query for BrowseSource {
    type Output = BrowseDto;
    const NAME: &'static str = "BrowseSource";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        if let Some(db) = &self.database {
            DbName::new(db)?;
        }
        if let Some(path) = &self.path {
            RemotePath::new(path)?;
        }
        if let Some(file) = &self.sqlite_file {
            arka_domain::tasks::SqliteFile::new(RemotePath::new(file)?, None)?;
        }
        Ok(())
    }
}

pub struct BrowseSourceHandler {
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
    connectors: Arc<ConnectorRegistry>,
}

impl BrowseSourceHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            servers: ctx.servers.clone(),
            secrets: ctx.secrets.clone(),
            connectors: ctx.connectors.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<BrowseSource> for BrowseSourceHandler {
    async fn handle(&self, query: BrowseSource) -> Result<BrowseDto, AppError> {
        let id: ServerId = parse_id(&query.server_id)?;
        let kind: AccessKind = query.access.into();
        let server = load_server(&*self.servers, id).await?;
        // Resolved: a tunnel through the server itself or with the SFTP login (SDD §6.2).
        let access = server
            .effective_access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
        let conn = resolve_access(
            &*self.secrets,
            id,
            server.host(),
            &access,
            BackupOptions::default().connect_timeout(),
        )
        .await?;
        if let Some(file) = &query.sqlite_file {
            let file = arka_domain::tasks::SqliteFile::new(RemotePath::new(file)?, None)?;
            let dumper = self.connectors.dumper(kind)?;
            let conn = conn.with_sqlite_file(file.path().clone());
            let catalog = dumper.inspect(&conn, &file.db_name()?).await?;
            let mut items: Vec<_> = catalog
                .tables
                .into_iter()
                .map(|t| TableEntryDto {
                    name: t.name,
                    kind: t.kind,
                    rows: t.rows,
                    size_bytes: t.size.bytes(),
                })
                .collect();
            items.sort_by_key(|t| std::cmp::Reverse(t.size_bytes));
            return Ok(BrowseDto::Tables {
                database: file.file_name().to_owned(),
                items,
            });
        }
        if kind.supports_databases() {
            let dumper = self.connectors.dumper(kind)?;
            return Ok(match &query.database {
                None => BrowseDto::Databases {
                    engine_version: None,
                    items: dumper
                        .list_databases(&conn)
                        .await?
                        .into_iter()
                        .map(|d| DatabaseEntryDto {
                            name: d.name,
                            size_bytes: d.size.map(|s| s.bytes()),
                            table_count: d.tables,
                        })
                        .collect(),
                },
                Some(db) => {
                    let catalog = dumper.inspect(&conn, &DbName::new(db)?).await?;
                    let mut items: Vec<_> = catalog
                        .tables
                        .into_iter()
                        .map(|t| TableEntryDto {
                            name: t.name,
                            kind: t.kind,
                            rows: t.rows,
                            size_bytes: t.size.bytes(),
                        })
                        .collect();
                    items.sort_by_key(|t| std::cmp::Reverse(t.size_bytes));
                    BrowseDto::Tables {
                        database: db.clone(),
                        items,
                    }
                }
            });
        }
        let source = self.connectors.file_source(kind)?;
        let path = RemotePath::new(query.path.as_deref().unwrap_or("/"))?;
        let mut items: Vec<_> = source
            .read_dir(&conn, &path)
            .await?
            .into_iter()
            .map(|e| DirEntryDto {
                name: e
                    .relative
                    .rsplit('/')
                    .next()
                    .unwrap_or(&e.relative)
                    .to_owned(),
                path: e.path,
                kind: e.kind,
                size_bytes: e.size,
                modified_at: e.modified.map(timestamp),
            })
            .collect();
        // Directories first, then by name.
        items.sort_by(|a, b| {
            (a.kind != EntryKind::Directory, &a.name)
                .cmp(&(b.kind != EntryKind::Directory, &b.name))
        });
        Ok(BrowseDto::Directory {
            path: path.to_string(),
            items,
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::{TestEnv, mysql_access, sftp_access};

    #[test]
    fn lists_databases_tables_and_directories() {
        let env = TestEnv::new();
        let server = env.seed_server("web-01", vec![mysql_access(), sftp_access(None)]);
        env.secrets.insert("arka/web-01/mysql", "pw");
        env.secrets.insert("arka/web-01/sftp", "pw");
        env.dumper.set_tables(&[("orders", 500), ("users", 900)]);
        env.files.add_file("/var/www/index.php", b"<?php");
        env.files.add_file("/var/www/assets/app.js", b"js");
        let ask = |access, database: Option<&str>, path: Option<&str>| {
            block_on(env.queries().ask(BrowseSource {
                server_id: server.id().to_string(),
                access,
                database: database.map(Into::into),
                path: path.map(Into::into),
                sqlite_file: None,
            }))
        };
        let dbs = ask(AccessKindDto::Mysql, None, None).unwrap();
        let BrowseDto::Databases { items, .. } = dbs else {
            panic!("databases expected")
        };
        assert_eq!(items[0].name, "shop");
        assert_eq!(items[0].size_bytes, Some(1400), "size from list_databases");
        assert_eq!(items[0].table_count, Some(2), "tables from list_databases");
        let tables = ask(AccessKindDto::Mysql, Some("shop"), None).unwrap();
        let BrowseDto::Tables { items, .. } = tables else {
            panic!("tables expected")
        };
        assert_eq!(items[0].name, "users", "biggest first");
        let dir = ask(AccessKindDto::Sftp, None, Some("/var/www")).unwrap();
        let BrowseDto::Directory { items, .. } = dir else {
            panic!("directory expected")
        };
        let names: Vec<_> = items.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(names, vec!["assets", "index.php"]);
        let err = ask(AccessKindDto::Local, None, None).unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.accessNotFound");
    }
}
