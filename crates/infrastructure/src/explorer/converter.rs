//! `DumpConverter` over `arka_engines::dump_to_sqlite`.

use std::path::Path;
use std::sync::Arc;

use arka_application::dto::DbEngine;
use arka_application::ports::{
    ColumnKind, ConnectorError, ConversionReport, ConvertOptions, ConvertedColumn, ConvertedIndex,
    ConvertedTable, DumpConverter, TransferContext, UnconvertedObject,
};
use arka_engines::dump_to_sqlite::{self, SqlDialect};
use arka_engines::{Progress, ProgressSink};
use async_trait::async_trait;
use futures::io::AsyncRead;

use crate::connectors::compat::FuturesRead;
use crate::connectors::{map_engine_error, to_transfer};

/// Converts MySQL/MariaDB or PostgreSQL dumps.
#[derive(Debug, Clone, Copy)]
pub struct EngineDumpConverter {
    dialect: SqlDialect,
}

impl EngineDumpConverter {
    #[must_use]
    pub const fn mysql() -> Self {
        Self {
            dialect: SqlDialect::MySql,
        }
    }

    #[must_use]
    pub const fn postgres() -> Self {
        Self {
            dialect: SqlDialect::Postgres,
        }
    }
}

struct Sink(TransferContext);

impl ProgressSink for Sink {
    fn report(&self, p: Progress) {
        self.0.report(to_transfer(p));
    }
}

const fn kind(k: dump_to_sqlite::ColumnKind) -> ColumnKind {
    use dump_to_sqlite::ColumnKind as E;
    match k {
        E::Integer => ColumnKind::Integer,
        E::Real => ColumnKind::Real,
        E::Decimal => ColumnKind::Decimal,
        E::Boolean => ColumnKind::Boolean,
        E::Text => ColumnKind::Text,
        E::Date => ColumnKind::Date,
        E::DateTime => ColumnKind::DateTime,
        E::Time => ColumnKind::Time,
        E::Json => ColumnKind::Json,
        E::Enum => ColumnKind::Enum,
        E::Binary => ColumnKind::Binary,
        E::Bit => ColumnKind::Bit,
        E::Uuid => ColumnKind::Uuid,
        E::Array => ColumnKind::Array,
        E::Other => ColumnKind::Other,
    }
}

fn report(r: dump_to_sqlite::ConversionReport) -> ConversionReport {
    ConversionReport {
        tables: r
            .tables
            .into_iter()
            .map(|t| ConvertedTable {
                name: t.name,
                columns: t
                    .columns
                    .into_iter()
                    .map(|c| ConvertedColumn {
                        name: c.name,
                        original_type: c.original_type,
                        sqlite_type: c.sqlite_type,
                        kind: kind(c.kind),
                        nullable: c.nullable,
                        primary_key: c.primary_key,
                    })
                    .collect(),
                primary_key: t.primary_key,
                indexes: t
                    .indexes
                    .into_iter()
                    .map(|i| ConvertedIndex {
                        name: i.name,
                        columns: i.columns,
                        unique: i.unique,
                        created: i.created,
                    })
                    .collect(),
                rows: t.rows,
                sampled: t.sampled,
                create_sql: t.create_sql,
                warnings: t.warnings,
            })
            .collect(),
        objects: r
            .objects
            .into_iter()
            .map(|o| UnconvertedObject {
                kind: o.kind,
                name: o.name,
                sql: o.sql,
            })
            .collect(),
        warnings: r.warnings,
        bytes_read: r.bytes_read,
    }
}

#[async_trait]
impl DumpConverter for EngineDumpConverter {
    fn supports(&self, engine: DbEngine) -> bool {
        matches!(
            (self.dialect, engine),
            (SqlDialect::MySql, DbEngine::Mysql) | (SqlDialect::Postgres, DbEngine::Postgres)
        )
    }

    async fn convert(
        &self,
        sql: Box<dyn AsyncRead + Unpin + Send>,
        target: &Path,
        opts: &ConvertOptions,
        ctx: &TransferContext,
    ) -> Result<ConversionReport, ConnectorError> {
        let opts = dump_to_sqlite::ConvertOptions {
            tables: opts.tables.clone(),
            sample_rows: opts.sample_rows,
            create_indexes: opts.create_indexes,
        };
        let sink: Arc<dyn ProgressSink> = Arc::new(Sink(ctx.clone()));
        dump_to_sqlite::convert(
            FuturesRead(sql),
            self.dialect,
            target,
            &opts,
            sink,
            &ctx.cancel,
        )
        .await
        .map(report)
        .map_err(map_engine_error)
    }
}
