//! `DumpConverter` of a SQLite version (SDD §14.13): the version **is** a SQLite database,
//! so nothing is converted. The file of the version is copied to the workspace as it is and
//! the report describes its tables (the sandbox then opens it read-only, views included).

use std::path::Path;

use arka_application::dto::DbEngine;
use arka_application::ports::{
    ColumnKind, ConnectorError, ConversionReport, ConvertOptions, ConvertedColumn, ConvertedIndex,
    ConvertedTable, DumpConverter, Transfer, TransferContext, UnconvertedObject,
};
use arka_engines::sqlite::{self, SqliteColumn};
use async_trait::async_trait;
use futures::io::AsyncRead;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::connectors::compat::FuturesRead;
use crate::connectors::{map_engine_error, map_io_error};

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct SqliteFileConverter;

/// What a declared type holds, with the affinity rules of SQLite (§3.1 of its datatypes
/// page) and the usual names (`DATE`, `BOOLEAN`, `JSON`, `UUID`).
fn kind_of(decl: &str) -> ColumnKind {
    let t = decl.to_ascii_lowercase();
    if t.contains("bool") {
        ColumnKind::Boolean
    } else if t.contains("datetime") || t.contains("timestamp") {
        ColumnKind::DateTime
    } else if t.contains("date") {
        ColumnKind::Date
    } else if t.contains("time") {
        ColumnKind::Time
    } else if t.contains("json") {
        ColumnKind::Json
    } else if t.contains("uuid") {
        ColumnKind::Uuid
    } else if t.contains("int") {
        ColumnKind::Integer
    } else if t.contains("char") || t.contains("clob") || t.contains("text") {
        ColumnKind::Text
    } else if t.contains("blob") {
        ColumnKind::Binary
    } else if t.contains("real") || t.contains("floa") || t.contains("doub") {
        ColumnKind::Real
    } else if t.contains("dec") || t.contains("num") {
        ColumnKind::Decimal
    } else {
        ColumnKind::Other
    }
}

/// The affinity SQLite gives a declared type.
fn affinity(decl: &str) -> &'static str {
    let t = decl.to_ascii_lowercase();
    if t.contains("int") {
        "INTEGER"
    } else if t.contains("char") || t.contains("clob") || t.contains("text") {
        "TEXT"
    } else if t.is_empty() || t.contains("blob") {
        "BLOB"
    } else if t.contains("real") || t.contains("floa") || t.contains("doub") {
        "REAL"
    } else {
        "NUMERIC"
    }
}

fn column(c: &SqliteColumn) -> ConvertedColumn {
    ConvertedColumn {
        name: c.name.clone(),
        original_type: c.decl_type.clone(),
        sqlite_type: if c.decl_type.is_empty() {
            String::new()
        } else {
            affinity(&c.decl_type).to_owned()
        },
        kind: kind_of(&c.decl_type),
        nullable: !c.not_null && c.pk == 0,
        primary_key: c.pk > 0,
    }
}

#[async_trait]
impl DumpConverter for SqliteFileConverter {
    fn supports(&self, engine: DbEngine) -> bool {
        engine == DbEngine::Sqlite
    }

    async fn convert(
        &self,
        data: Box<dyn AsyncRead + Unpin + Send>,
        target: &Path,
        _opts: &ConvertOptions,
        ctx: &TransferContext,
    ) -> Result<ConversionReport, ConnectorError> {
        let context = target.display().to_string();
        let mut reader = FuturesRead(data);
        let mut file = tokio::fs::File::create(target)
            .await
            .map_err(|e| map_io_error(&e, &context))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut total = 0u64;
        loop {
            ctx.check()?;
            let n = reader
                .read(&mut buf)
                .await
                .map_err(|e| map_io_error(&e, "version"))?;
            if n == 0 {
                break;
            }
            file.write_all(&buf[..n])
                .await
                .map_err(|e| map_io_error(&e, &context))?;
            total += n as u64;
            ctx.report(Transfer {
                bytes: total,
                items: 0,
                current_item: None,
            });
        }
        file.flush().await.map_err(|e| map_io_error(&e, &context))?;
        drop(file);
        let detail = sqlite::schema_details_async(target.to_path_buf(), &ctx.cancel)
            .await
            .map_err(map_engine_error)?;
        let mut rows = 0u64;
        let tables = detail
            .tables
            .into_iter()
            .map(|t| {
                rows += t.rows.unwrap_or(0);
                ctx.report(Transfer {
                    bytes: total,
                    items: rows,
                    current_item: Some(t.name.clone()),
                });
                let mut primary: Vec<(u32, String)> = t
                    .columns
                    .iter()
                    .filter(|c| c.pk > 0)
                    .map(|c| (c.pk, c.name.clone()))
                    .collect();
                primary.sort();
                ConvertedTable {
                    columns: t.columns.iter().map(column).collect(),
                    primary_key: primary.into_iter().map(|(_, n)| n).collect(),
                    indexes: t
                        .indexes
                        .iter()
                        .filter(|i| i.origin != "pk")
                        .map(|i| ConvertedIndex {
                            name: i.name.clone(),
                            columns: i.columns.clone(),
                            unique: i.unique,
                            created: true,
                        })
                        .collect(),
                    rows: t.rows.unwrap_or(0),
                    sampled: false,
                    create_sql: t.create_sql,
                    warnings: if t.rows.is_none() {
                        vec!["Tabla virtual: su módulo no está disponible en Arka".to_owned()]
                    } else {
                        Vec::new()
                    },
                    name: t.name,
                }
            })
            .collect();
        Ok(ConversionReport {
            tables,
            objects: detail
                .others
                .into_iter()
                .map(|(kind, name, sql)| UnconvertedObject { kind, name, sql })
                .collect(),
            warnings: Vec::new(),
            bytes_read: total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_types_map_to_kinds_and_affinities() {
        assert_eq!(kind_of("INTEGER"), ColumnKind::Integer);
        assert_eq!(kind_of("varchar(20)"), ColumnKind::Text);
        assert_eq!(kind_of("DATETIME"), ColumnKind::DateTime);
        assert_eq!(kind_of("date"), ColumnKind::Date);
        assert_eq!(kind_of("BOOLEAN"), ColumnKind::Boolean);
        assert_eq!(kind_of("DECIMAL(10,2)"), ColumnKind::Decimal);
        assert_eq!(kind_of(""), ColumnKind::Other);
        assert_eq!(affinity("BIGINT"), "INTEGER");
        assert_eq!(affinity("DOUBLE"), "REAL");
        assert_eq!(affinity("DECIMAL"), "NUMERIC");
        assert_eq!(affinity("BLOB"), "BLOB");
    }

    #[tokio::test]
    async fn a_sqlite_version_opens_without_converting() {
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("app.db");
        let conn = rusqlite::Connection::open(&source).unwrap();
        conn.execute_batch(
            "CREATE TABLE t (id INTEGER PRIMARY KEY, name TEXT NOT NULL, at DATETIME);
             CREATE UNIQUE INDEX t_name ON t (name);
             CREATE VIEW v AS SELECT name FROM t;
             INSERT INTO t (name) VALUES ('a'), ('b');",
        )
        .unwrap();
        drop(conn);
        let bytes = std::fs::read(&source).unwrap();
        let target = dir.path().join("explore.sqlite");
        let report = SqliteFileConverter
            .convert(
                Box::new(futures::io::Cursor::new(bytes)),
                &target,
                &ConvertOptions::default(),
                &TransferContext::detached(tokio_util::sync::CancellationToken::new()),
            )
            .await
            .unwrap();
        assert_eq!(report.tables.len(), 1);
        let t = &report.tables[0];
        assert_eq!(t.rows, 2);
        assert_eq!(t.primary_key, vec!["id".to_owned()]);
        assert_eq!(t.columns[2].kind, ColumnKind::DateTime);
        assert!(t.indexes.iter().any(|i| i.name == "t_name" && i.unique));
        assert!(
            report
                .objects
                .iter()
                .any(|o| o.kind == "view" && o.name == "v")
        );
    }
}
