//! Volcado nativo de MySQL/MariaDB (SDD ADR-007 y §11.3).
//!
//! Implementado sobre `mysql_async` usando el **protocolo de texto**: cada
//! valor llega como los bytes que imprimiría el servidor (igual que
//! `mysqldump`), con los metadatos de columna (tipo, flags y juego de
//! caracteres) para decidir el literal correcto. Las filas se leen en
//! *streaming* desde el socket y se escriben en lotes de ~1 MB, sin cargar
//! tablas en memoria.
//!
//! El `.sql` resultante usa `DELIMITER ;;` para triggers y rutinas, así que se
//! restaura con el cliente `mysql`/`mariadb` (como el de `mysqldump`).

pub(crate) mod conn;
pub(crate) mod escape;

use std::time::{Duration, Instant};

use futures_util::TryStreamExt;
use mysql_async::prelude::Queryable;
use mysql_async::{Conn, Row, Value};
use tokio::io::{AsyncWrite, AsyncWriteExt};

pub use conn::{MySqlConnInfo, TlsMode};

use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};
use conn::{connect, kill_connection, map_err};
use escape::{ValueEncoding, classify, quote_ident, quote_str, strip_definer, write_value};

/// A database visible to the user, with its size and table count (`information_schema`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MySqlDatabase {
    pub name: String,
    /// `DATA_LENGTH + INDEX_LENGTH` over its tables (0 when empty).
    pub size_bytes: u64,
    /// Tables and views visible to the user (0 when empty).
    pub table_count: u32,
}

/// Resultado de `probe`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProbeResult {
    /// Tiempo de conexión + `SELECT VERSION()`.
    pub latency: Duration,
    pub server_version: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableKind {
    Table,
    View,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableInfo {
    pub name: String,
    pub kind: TableKind,
    /// Estimación de `information_schema` (puede estar desfasada; 0 en vistas).
    pub rows_estimate: u64,
    /// `DATA_LENGTH` de `information_schema` (0 en vistas).
    pub data_bytes: u64,
    /// `INDEX_LENGTH` de `information_schema` (0 en vistas).
    pub index_bytes: u64,
    /// `ENGINE` y `TABLE_COLLATION` (`None` en vistas).
    pub engine: Option<String>,
    pub collation: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbCatalog {
    pub server_version: String,
    pub tables: Vec<TableInfo>,
}

/// Qué se vuelca y cómo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpOptions {
    /// Tablas y vistas a incluir; `None` = todas.
    pub tables: Option<Vec<String>>,
    /// Tablas y vistas a excluir por completo.
    pub exclude_tables: Vec<String>,
    /// Tablas de las que solo se vuelca el DDL (sin datos).
    pub exclude_data: Vec<String>,
    /// Solo DDL para todas las tablas.
    pub schema_only: bool,
    pub include_views: bool,
    pub include_triggers: bool,
    pub include_routines: bool,
    pub include_events: bool,
    /// Quita `DEFINER=…` de vistas, triggers, rutinas y eventos para poder
    /// restaurar con otro usuario.
    pub strip_definers: bool,
    /// Tamaño objetivo de cada `INSERT` multi-fila (y de cada escritura).
    pub batch_bytes: usize,
    /// Cada cuántas filas se comprueba la cancelación.
    pub cancel_check_rows: u64,
}

impl Default for DumpOptions {
    fn default() -> Self {
        Self {
            tables: None,
            exclude_tables: Vec::new(),
            exclude_data: Vec::new(),
            schema_only: false,
            include_views: true,
            // Everything a restore needs (like `mysqldump --routines --triggers --events`):
            // a view that calls a stored function cannot be created without the function.
            include_triggers: true,
            include_routines: true,
            include_events: true,
            strip_definers: true,
            batch_bytes: 1024 * 1024,
            cancel_check_rows: 1000,
        }
    }
}

impl DumpOptions {
    fn selects(&self, name: &str) -> bool {
        let included = self
            .tables
            .as_ref()
            .is_none_or(|list| list.iter().any(|t| t == name));
        included && !self.exclude_tables.iter().any(|t| t == name)
    }

    fn dumps_data_of(&self, name: &str) -> bool {
        !self.schema_only && !self.exclude_data.iter().any(|t| t == name)
    }
}

/// Estadísticas de una tabla volcada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableDumpStats {
    pub name: String,
    pub rows: u64,
    /// Bytes de SQL escritos para la tabla (DDL + datos).
    pub bytes: u64,
    pub duration: Duration,
    /// SHA-256 (hex) de la sección de la tabla en el volcado (DDL + datos).
    pub sha256: String,
    /// `CREATE TABLE …` tal como se volcó.
    pub create_sql: String,
    /// De `information_schema`.
    pub engine: Option<String>,
    pub collation: Option<String>,
    pub data_bytes: u64,
    pub index_bytes: u64,
}

/// Una vista, rutina, trigger o evento volcado (para el índice de la versión).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpObject {
    /// `view`, `procedure`, `function`, `trigger` o `event`.
    pub kind: String,
    pub name: String,
    /// SHA-256 (hex) de la definición tal como se volcó.
    pub definition_sha256: String,
    /// `DEFINER` original (`usuario@host`), aunque el volcado lo quite.
    pub definer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DumpStats {
    pub server_version: String,
    pub per_table: Vec<TableDumpStats>,
    pub views: u64,
    pub triggers: u64,
    pub routines: u64,
    pub events: u64,
    pub total_rows: u64,
    pub total_bytes: u64,
    pub duration: Duration,
    /// Vistas, rutinas, triggers y eventos, en orden de volcado.
    pub objects: Vec<DumpObject>,
}

/// Comprueba la conexión y mide la latencia.
pub async fn probe(conn: &MySqlConnInfo) -> Result<ProbeResult> {
    let start = Instant::now();
    let (mut c, _) = connect(conn, conn.database.as_deref()).await?;
    let version = server_version(&mut c).await?;
    let latency = start.elapsed();
    let _ = c.disconnect().await;
    Ok(ProbeResult {
        latency,
        server_version: version,
    })
}

/// The folder where the server keeps its data (`SELECT @@datadir`, SDD §10.9). `None` when
/// the user may not read it.
pub async fn data_dir(conn: &MySqlConnInfo) -> Result<Option<String>> {
    let (mut c, _) = connect(conn, conn.database.as_deref()).await?;
    let dir: Option<Option<String>> = match c.query_first("SELECT @@datadir").await {
        Ok(dir) => dir,
        Err(e) => match map_err(e) {
            EngineError::PermissionDenied(_) => None,
            other => {
                let _ = c.disconnect().await;
                return Err(other);
            }
        },
    };
    let _ = c.disconnect().await;
    Ok(dir.flatten().filter(|d| !d.trim().is_empty()))
}

/// Databases visible to the user (system schemas excluded), with their size
/// (`DATA_LENGTH + INDEX_LENGTH`) and their number of tables and views.
pub async fn list_databases(conn: &MySqlConnInfo) -> Result<Vec<MySqlDatabase>> {
    let (mut c, _) = connect(conn, conn.database.as_deref()).await?;
    // `SUM` over `information_schema` returns DECIMAL: cast to `UNSIGNED` so the driver
    // delivers a number, not its text.
    type Row = (String, u64, u64);
    let rows: Vec<Row> = c
        .query(
            "SELECT s.schema_name, \
             CAST(COALESCE(SUM(t.data_length + t.index_length), 0) AS UNSIGNED), \
             COUNT(t.table_name) \
             FROM information_schema.schemata s \
             LEFT JOIN information_schema.tables t ON t.table_schema = s.schema_name \
             WHERE s.schema_name NOT IN ('information_schema','performance_schema','mysql','sys') \
             GROUP BY s.schema_name ORDER BY s.schema_name",
        )
        .await
        .map_err(map_err)?;
    let _ = c.disconnect().await;
    Ok(rows
        .into_iter()
        .map(|(name, size_bytes, table_count)| MySqlDatabase {
            name,
            size_bytes,
            table_count: u32::try_from(table_count).unwrap_or(u32::MAX),
        })
        .collect())
}

/// Catálogo de tablas y vistas de `db`.
pub async fn inspect(conn: &MySqlConnInfo, db: &str) -> Result<DbCatalog> {
    let (mut c, _) = connect(conn, Some(db)).await?;
    let version = server_version(&mut c).await?;
    let tables = load_tables(&mut c, db).await?;
    let _ = c.disconnect().await;
    Ok(DbCatalog {
        server_version: version,
        tables,
    })
}

/// Estimación del tamaño del volcado en bytes (para comprobar el espacio
/// libre antes de empezar). Se basa en `DATA_LENGTH`, que suele ser del mismo
/// orden que el SQL generado.
pub async fn estimate(conn: &MySqlConnInfo, db: &str, opts: &DumpOptions) -> Result<u64> {
    let catalog = inspect(conn, db).await?;
    Ok(estimate_from_catalog(&catalog.tables, opts))
}

fn estimate_from_catalog(tables: &[TableInfo], opts: &DumpOptions) -> u64 {
    const DDL_OVERHEAD: u64 = 4 * 1024;
    tables
        .iter()
        .filter(|t| opts.selects(&t.name))
        .map(|t| match t.kind {
            TableKind::Table if opts.dumps_data_of(&t.name) => t.data_bytes + DDL_OVERHEAD,
            _ => DDL_OVERHEAD,
        })
        .sum()
}

async fn server_version(c: &mut Conn) -> Result<String> {
    let v: Option<String> = c.query_first("SELECT VERSION()").await.map_err(map_err)?;
    v.ok_or_else(|| EngineError::Protocol("SELECT VERSION() returned no rows".to_owned()))
}

async fn load_tables(c: &mut Conn, db: &str) -> Result<Vec<TableInfo>> {
    // En MySQL 8 las estadísticas de information_schema se cachean; se pide
    // que no (en MariaDB la variable no existe y se ignora el error).
    let _ = c
        .query_drop("SET SESSION information_schema_stats_expiry = 0")
        .await;
    let exists: Option<String> = c
        .query_first(format!(
            "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = {}",
            quote_str(db)
        ))
        .await
        .map_err(map_err)?;
    if exists.is_none() {
        return Err(EngineError::NotFound(format!("database {db}")));
    }
    type TableRow = (
        String,
        String,
        Option<u64>,
        Option<u64>,
        Option<u64>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<TableRow> = c
        .query(format!(
            "SELECT TABLE_NAME, TABLE_TYPE, TABLE_ROWS, DATA_LENGTH, INDEX_LENGTH, ENGINE, \
             TABLE_COLLATION FROM information_schema.TABLES WHERE TABLE_SCHEMA = {} \
             ORDER BY TABLE_NAME",
            quote_str(db)
        ))
        .await
        .map_err(map_err)?;
    let mut out = Vec::with_capacity(rows.len());
    for (name, kind, rows_est, data, index, engine, collation) in rows {
        let kind = match kind.as_str() {
            "VIEW" | "SYSTEM VIEW" => TableKind::View,
            "BASE TABLE" | "SYSTEM VERSIONED" => TableKind::Table,
            other => {
                tracing::warn!(table = %name, kind = other, "skipping unsupported table type");
                continue;
            }
        };
        let is_view = kind == TableKind::View;
        out.push(TableInfo {
            name,
            kind,
            rows_estimate: if is_view { 0 } else { rows_est.unwrap_or(0) },
            data_bytes: if is_view { 0 } else { data.unwrap_or(0) },
            index_bytes: if is_view { 0 } else { index.unwrap_or(0) },
            engine: engine.filter(|_| !is_view),
            collation: collation.filter(|_| !is_view),
        });
    }
    Ok(out)
}

/// Vuelca `db` a `writer` en un snapshot consistente (SDD §11.3).
///
/// Orden: cabecera → tablas (DDL + datos) → rutinas → vistas → triggers →
/// eventos → pie. La cancelación se comprueba entre objetos y cada
/// `cancel_check_rows` filas; al cancelar se devuelve `EngineError::Cancelled`
/// y el contenido parcial del writer debe descartarse.
pub async fn dump<W>(
    conn: &MySqlConnInfo,
    db: &str,
    opts: &DumpOptions,
    writer: &mut W,
    progress: &dyn ProgressSink,
    cancel: &CancellationToken,
) -> Result<DumpStats>
where
    W: AsyncWrite + Unpin + Send + ?Sized,
{
    if cancel.is_cancelled() {
        return Err(EngineError::Cancelled);
    }
    let (mut c, conn_opts) = connect(conn, Some(db)).await?;
    let connection_id = c.id();
    let mut dumper = Dumper {
        conn: &mut c,
        db,
        opts,
        out: Output::new(writer, opts.batch_bytes),
        progress,
        cancel,
        bytes_total: None,
        items_total: 0,
        items_done: 0,
        objects: Vec::new(),
    };
    let res = dumper.run().await;
    match res {
        Ok(stats) => {
            let _ = c.disconnect().await;
            Ok(stats)
        }
        Err(e) => {
            tracing::debug!(db, "dump aborted: {e}");
            // Evita que el driver drene el resto del SELECT en segundo plano.
            kill_connection(&conn_opts, connection_id).await;
            drop(c);
            Err(e)
        }
    }
}

/// Búfer de salida que agrupa escrituras de ~`batch` bytes.
struct Output<'w, W: ?Sized> {
    writer: &'w mut W,
    buf: Vec<u8>,
    batch: usize,
    written: u64,
    /// SHA-256 of the current section (a table): bytes of `buf` from `.1` on are not hashed
    /// yet.
    section: Option<(sha2::Sha256, usize)>,
}

impl<'w, W> Output<'w, W>
where
    W: AsyncWrite + Unpin + Send + ?Sized,
{
    fn new(writer: &'w mut W, batch: usize) -> Self {
        let batch = batch.max(4096);
        Self {
            writer,
            buf: Vec::with_capacity(batch + batch / 4),
            batch,
            written: 0,
            section: None,
        }
    }

    /// Starts hashing what is written from now on.
    fn begin_section(&mut self) {
        use sha2::Digest;
        self.section = Some((sha2::Sha256::new(), self.buf.len()));
    }

    /// Ends the section and returns its SHA-256 (hex).
    fn end_section(&mut self) -> String {
        use sha2::Digest;
        let Some((mut hasher, from)) = self.section.take() else {
            return String::new();
        };
        hasher.update(self.buf.get(from..).unwrap_or_default());
        hasher
            .finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    fn push_str(&mut self, s: &str) {
        self.buf.extend_from_slice(s.as_bytes());
    }

    /// Bytes totales (escritos + pendientes en el búfer).
    fn position(&self) -> u64 {
        self.written + self.buf.len() as u64
    }

    async fn flush_buf(&mut self) -> Result<()> {
        if !self.buf.is_empty() {
            if let Some((hasher, from)) = &mut self.section {
                use sha2::Digest;
                hasher.update(self.buf.get(*from..).unwrap_or_default());
                *from = 0;
            }
            self.writer
                .write_all(&self.buf)
                .await
                .map_err(|e| EngineError::from_io(&e, "writing dump"))?;
            self.written += self.buf.len() as u64;
            self.buf.clear();
        }
        Ok(())
    }

    async fn maybe_flush(&mut self) -> Result<bool> {
        if self.buf.len() >= self.batch {
            self.flush_buf().await?;
            return Ok(true);
        }
        Ok(false)
    }

    async fn finish(&mut self) -> Result<()> {
        self.flush_buf().await?;
        self.writer
            .flush()
            .await
            .map_err(|e| EngineError::from_io(&e, "flushing dump"))
    }
}

struct Dumper<'a, 'w, W: ?Sized> {
    conn: &'a mut Conn,
    db: &'a str,
    opts: &'a DumpOptions,
    out: Output<'w, W>,
    progress: &'a dyn ProgressSink,
    cancel: &'a CancellationToken,
    bytes_total: Option<u64>,
    items_total: u64,
    items_done: u64,
    objects: Vec<DumpObject>,
}

fn sha256_hex(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

impl<W> Dumper<'_, '_, W>
where
    W: AsyncWrite + Unpin + Send + ?Sized,
{
    fn check_cancel(&self) -> Result<()> {
        crate::common::check_cancelled(self.cancel)
    }

    fn report(&self, current: Option<&str>) {
        self.progress.report(Progress {
            bytes_done: self.out.position(),
            bytes_total: self.bytes_total,
            items_done: self.items_done,
            items_total: Some(self.items_total),
            current_item: current.map(str::to_owned),
        });
    }

    async fn exec(&mut self, sql: &str) -> Result<()> {
        self.conn.query_drop(sql).await.map_err(map_err)
    }

    async fn run(&mut self) -> Result<DumpStats> {
        let started = Instant::now();
        // Sesión: utf8mb4, UTC, sin modos que alteren el DDL (ANSI_QUOTES...).
        for stmt in [
            "SET NAMES utf8mb4",
            "SET SESSION time_zone = '+00:00'",
            "SET SESSION sql_mode = ''",
            "SET SESSION sql_quote_show_create = 1",
            "SET SESSION net_write_timeout = 3600",
            "SET SESSION net_read_timeout = 3600",
        ] {
            self.exec(stmt).await?;
        }
        // 1. Snapshot consistente.
        self.exec("SET SESSION TRANSACTION ISOLATION LEVEL REPEATABLE READ")
            .await?;
        self.exec("START TRANSACTION WITH CONSISTENT SNAPSHOT")
            .await?;

        let version = server_version(self.conn).await?;
        let started_at: Option<String> = self
            .conn
            .query_first("SELECT DATE_FORMAT(UTC_TIMESTAMP(), '%Y-%m-%dT%H:%i:%sZ')")
            .await
            .map_err(map_err)?;
        let catalog = load_tables(self.conn, self.db).await?;
        let selected: Vec<&TableInfo> = catalog
            .iter()
            .filter(|t| self.opts.selects(&t.name))
            .collect();
        let tables: Vec<&TableInfo> = selected
            .iter()
            .copied()
            .filter(|t| t.kind == TableKind::Table)
            .collect();
        let views: Vec<&TableInfo> = if self.opts.include_views {
            selected
                .iter()
                .copied()
                .filter(|t| t.kind == TableKind::View)
                .collect()
        } else {
            Vec::new()
        };
        self.items_total = (tables.len() + views.len()) as u64;
        self.bytes_total = Some(estimate_from_catalog(&catalog, self.opts));

        // 2. Cabecera.
        self.write_header(&version, started_at.as_deref().unwrap_or("?"));
        self.report(None);

        // 3. Tablas.
        let mut per_table = Vec::with_capacity(tables.len());
        let mut total_rows = 0;
        for t in &tables {
            self.check_cancel()?;
            let stats = self.dump_table(t).await?;
            total_rows += stats.rows;
            per_table.push(stats);
            self.items_done += 1;
            self.report(Some(&t.name));
        }

        // 4. Rutinas, vistas, triggers y eventos.
        let routines = if self.opts.include_routines {
            self.dump_routines().await?
        } else {
            0
        };
        self.check_cancel()?;
        let view_count = self.dump_views(&views).await?;
        let triggers = if self.opts.include_triggers {
            let names: Vec<&str> = tables.iter().map(|t| t.name.as_str()).collect();
            self.dump_triggers(&names).await?
        } else {
            0
        };
        let events = if self.opts.include_events {
            self.dump_events().await?
        } else {
            0
        };

        // 5. Fin del snapshot y pie.
        self.exec("COMMIT").await?;
        self.write_footer();
        self.out.finish().await?;
        self.report(None);

        Ok(DumpStats {
            server_version: version,
            per_table,
            views: view_count,
            triggers,
            routines,
            events,
            total_rows,
            total_bytes: self.out.written,
            duration: started.elapsed(),
            objects: std::mem::take(&mut self.objects),
        })
    }

    fn write_header(&mut self, version: &str, started_at: &str) {
        let db = self.db.replace('\n', " ");
        let header = format!(
            "-- Arka native MySQL dump\n\
             --\n\
             -- Database: {db}\n\
             -- Server version: {version}\n\
             -- Started (UTC): {started_at}\n\
             -- ------------------------------------------------------\n\n\
             SET @OLD_CHARACTER_SET_CLIENT=@@CHARACTER_SET_CLIENT;\n\
             SET @OLD_CHARACTER_SET_RESULTS=@@CHARACTER_SET_RESULTS;\n\
             SET @OLD_COLLATION_CONNECTION=@@COLLATION_CONNECTION;\n\
             SET NAMES utf8mb4;\n\
             SET @OLD_TIME_ZONE=@@TIME_ZONE;\n\
             SET TIME_ZONE='+00:00';\n\
             SET @OLD_UNIQUE_CHECKS=@@UNIQUE_CHECKS, UNIQUE_CHECKS=0;\n\
             SET @OLD_FOREIGN_KEY_CHECKS=@@FOREIGN_KEY_CHECKS, FOREIGN_KEY_CHECKS=0;\n\
             SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO';\n\
             SET @OLD_SQL_NOTES=@@SQL_NOTES, SQL_NOTES=0;\n\n"
        );
        self.out.push_str(&header);
    }

    fn write_footer(&mut self) {
        self.out.push_str(
            "SET SQL_MODE=@OLD_SQL_MODE;\n\
             SET FOREIGN_KEY_CHECKS=@OLD_FOREIGN_KEY_CHECKS;\n\
             SET UNIQUE_CHECKS=@OLD_UNIQUE_CHECKS;\n\
             SET TIME_ZONE=@OLD_TIME_ZONE;\n\
             SET CHARACTER_SET_CLIENT=@OLD_CHARACTER_SET_CLIENT;\n\
             SET CHARACTER_SET_RESULTS=@OLD_CHARACTER_SET_RESULTS;\n\
             SET COLLATION_CONNECTION=@OLD_COLLATION_CONNECTION;\n\
             SET SQL_NOTES=@OLD_SQL_NOTES;\n\n\
             -- Dump completed\n",
        );
    }

    fn ddl(&self, ddl: &str) -> String {
        if self.opts.strip_definers {
            strip_definer(ddl)
        } else {
            ddl.to_owned()
        }
    }

    async fn show_create(&mut self, sql: &str, column: usize) -> Result<Option<(Row, String)>> {
        let row: Option<Row> = self.conn.query_first(sql).await.map_err(map_err)?;
        Ok(row.map(|r| {
            let text = row_text(&r, column);
            (r, text)
        }))
    }

    async fn dump_table(&mut self, info: &TableInfo) -> Result<TableDumpStats> {
        let name = info.name.as_str();
        let started = Instant::now();
        let start_pos = self.out.position();
        self.out.begin_section();
        let ident = quote_ident(name);
        self.report(Some(name));

        let Some((_, create)) = self
            .show_create(&format!("SHOW CREATE TABLE {ident}"), 1)
            .await?
        else {
            return Err(EngineError::NotFound(format!("table {name}")));
        };
        self.out.push_str(&format!(
            "--\n-- Table structure for table {ident}\n--\n\n\
             DROP TABLE IF EXISTS {ident};\n{create};\n\n"
        ));

        let mut rows = 0;
        if self.opts.dumps_data_of(name) {
            rows = self.dump_rows(name, &ident).await?;
        }
        let sha256 = self.out.end_section();
        self.out.maybe_flush().await?;
        Ok(TableDumpStats {
            name: name.to_owned(),
            rows,
            bytes: self.out.position() - start_pos,
            duration: started.elapsed(),
            sha256,
            create_sql: create,
            engine: info.engine.clone(),
            collation: info.collation.clone(),
            data_bytes: info.data_bytes,
            index_bytes: info.index_bytes,
        })
    }

    /// Insertable columns with their `DATA_TYPE`.
    async fn insertable_columns(&mut self, table: &str) -> Result<Vec<(String, String)>> {
        // Las columnas generadas (VIRTUAL/STORED/PERSISTENT) no se pueden insertar.
        // Ojo: MySQL 8 marca como 'DEFAULT_GENERATED' las columnas con DEFAULT
        // de expresión, que sí se insertan.
        let cols: Vec<(String, String, String)> = self
            .conn
            .query(format!(
                "SELECT COLUMN_NAME, EXTRA, DATA_TYPE FROM information_schema.COLUMNS \
                 WHERE TABLE_SCHEMA = {} AND TABLE_NAME = {} ORDER BY ORDINAL_POSITION",
                quote_str(self.db),
                quote_str(table)
            ))
            .await
            .map_err(map_err)?;
        Ok(cols
            .into_iter()
            .filter(|(_, extra, _)| {
                let e = extra.to_ascii_uppercase();
                !(e.contains("VIRTUAL GENERATED")
                    || e.contains("STORED GENERATED")
                    || e.contains("PERSISTENT GENERATED"))
            })
            .map(|(c, _, t)| (c, t))
            .collect())
    }

    async fn dump_rows(&mut self, name: &str, ident: &str) -> Result<u64> {
        let columns = self.insertable_columns(name).await?;
        if columns.is_empty() {
            return Ok(0);
        }
        let col_list = columns
            .iter()
            .map(|(c, _)| quote_ident(c))
            .collect::<Vec<_>>()
            .join(",");
        let select_list = columns
            .iter()
            .map(|(c, data_type)| select_expr(c, data_type))
            .collect::<Vec<_>>()
            .join(",");
        let insert_prefix = format!("INSERT INTO {ident} ({col_list}) VALUES ");
        let select = format!("SELECT {select_list} FROM {ident}");

        self.out
            .push_str(&format!("--\n-- Dumping data for table {ident}\n--\n\n"));

        let check_every = self.opts.cancel_check_rows.max(1);
        let batch = self.out.batch;
        let cancel = self.cancel;
        let progress = self.progress;
        let (items_done, items_total, bytes_total) =
            (self.items_done, self.items_total, self.bytes_total);

        let mut result = self.conn.query_iter(select).await.map_err(map_err)?;
        let Some(mut stream) = result.stream::<Row>().await.map_err(map_err)? else {
            return Ok(0);
        };
        let encodings: Vec<ValueEncoding> = stream
            .columns_ref()
            .iter()
            .map(|c| classify(c.column_type(), c.flags(), c.character_set()))
            .collect();

        let out = &mut self.out;
        let mut rows: u64 = 0;
        let mut stmt_len: usize = 0;
        while let Some(row) = stream.try_next().await.map_err(map_err)? {
            if stmt_len == 0 {
                out.buf.extend_from_slice(insert_prefix.as_bytes());
                stmt_len = insert_prefix.len();
            } else {
                out.buf.push(b',');
            }
            let before = out.buf.len();
            out.buf.push(b'(');
            for (i, enc) in encodings.iter().enumerate() {
                if i > 0 {
                    out.buf.push(b',');
                }
                let value = match row.as_ref(i) {
                    None | Some(Value::NULL) => None,
                    Some(Value::Bytes(b)) => Some(b.as_slice()),
                    Some(other) => {
                        // El protocolo de texto solo devuelve NULL o bytes.
                        return Err(EngineError::Protocol(format!(
                            "unexpected binary value in text protocol: {other:?}"
                        )));
                    }
                };
                write_value(&mut out.buf, *enc, value);
            }
            out.buf.push(b')');
            stmt_len += out.buf.len() - before;
            rows += 1;

            if stmt_len >= batch {
                out.buf.extend_from_slice(b";\n");
                stmt_len = 0;
                out.flush_buf().await?;
                progress.report(Progress {
                    bytes_done: out.position(),
                    bytes_total,
                    items_done,
                    items_total: Some(items_total),
                    current_item: Some(name.to_owned()),
                });
            }
            if rows.is_multiple_of(check_every) && cancel.is_cancelled() {
                return Err(EngineError::Cancelled);
            }
        }
        drop(stream);
        drop(result);
        if stmt_len > 0 {
            self.out.buf.extend_from_slice(b";\n");
        }
        self.out.push_str("\n");
        Ok(rows)
    }

    async fn dump_views(&mut self, views: &[&TableInfo]) -> Result<u64> {
        if views.is_empty() {
            return Ok(0);
        }
        let mut defs = Vec::with_capacity(views.len());
        for v in views {
            self.check_cancel()?;
            let ident = quote_ident(&v.name);
            let Some((_, create)) = self
                .show_create(&format!("SHOW CREATE VIEW {ident}"), 1)
                .await?
            else {
                return Err(EngineError::NotFound(format!("view {}", v.name)));
            };
            defs.push((v.name.clone(), self.ddl(&create)));
        }
        let definers: Vec<(String, String)> = self
            .conn
            .query(format!(
                "SELECT TABLE_NAME, DEFINER FROM information_schema.VIEWS \
                 WHERE TABLE_SCHEMA = {}",
                quote_str(self.db)
            ))
            .await
            .map_err(map_err)?;
        let ordered = order_views(defs);
        for (name, create) in &ordered {
            self.objects.push(DumpObject {
                kind: "view".to_owned(),
                name: name.clone(),
                definition_sha256: sha256_hex(create),
                definer: definers
                    .iter()
                    .find(|(v, _)| v == name)
                    .map(|(_, d)| d.clone()),
            });
            let ident = quote_ident(name);
            self.out.push_str(&format!(
                "--\n-- View structure for view {ident}\n--\n\n\
                 DROP VIEW IF EXISTS {ident};\n{create};\n\n"
            ));
            self.items_done += 1;
            self.out.maybe_flush().await?;
            self.report(Some(name));
        }
        Ok(ordered.len() as u64)
    }

    /// Escribe un objeto con cuerpo compuesto entre `DELIMITER ;;`, con su
    /// propio `sql_mode`.
    fn push_compound(&mut self, comment: &str, drop: &str, sql_mode: &str, create: &str) {
        let mode = quote_str(sql_mode);
        self.out.push_str(&format!(
            "--\n-- {comment}\n--\n\n\
             {drop};\n\
             DELIMITER ;;\n\
             SET @saved_sql_mode = @@sql_mode ;;\n\
             SET sql_mode = {mode} ;;\n\
             {create} ;;\n\
             SET sql_mode = @saved_sql_mode ;;\n\
             DELIMITER ;\n\n"
        ));
    }

    async fn dump_triggers(&mut self, tables: &[&str]) -> Result<u64> {
        let mut self_definers: Vec<Option<String>> = Vec::new();
        let list: Vec<String> = self
            .conn
            .query(format!(
                "SELECT TRIGGER_NAME, EVENT_OBJECT_TABLE, DEFINER FROM information_schema.TRIGGERS \
                 WHERE TRIGGER_SCHEMA = {} ORDER BY EVENT_OBJECT_TABLE, ACTION_ORDER, TRIGGER_NAME",
                quote_str(self.db)
            ))
            .await
            .map_err(map_err)?
            .into_iter()
            .filter(|(_, table, _): &(String, String, Option<String>)| {
                tables.contains(&table.as_str())
            })
            .map(|(name, _, definer)| (name, definer))
            .collect::<Vec<(String, Option<String>)>>()
            .into_iter()
            .map(|(name, definer)| {
                self_definers.push(definer);
                name
            })
            .collect();
        for (i, name) in list.iter().enumerate() {
            self.check_cancel()?;
            let ident = quote_ident(name);
            // Columnas: Trigger, sql_mode, SQL Original Statement, ...
            let Some((row, create)) = self
                .show_create(&format!("SHOW CREATE TRIGGER {ident}"), 2)
                .await?
            else {
                continue;
            };
            let mode = row_text(&row, 1);
            let create = self.ddl(&create);
            self.objects.push(DumpObject {
                kind: "trigger".to_owned(),
                name: name.clone(),
                definition_sha256: sha256_hex(&create),
                definer: self_definers.get(i).cloned().flatten(),
            });
            self.push_compound(
                &format!("Trigger {ident}"),
                &format!("DROP TRIGGER IF EXISTS {ident}"),
                &mode,
                &create,
            );
            self.out.maybe_flush().await?;
        }
        Ok(list.len() as u64)
    }

    async fn dump_routines(&mut self) -> Result<u64> {
        let list: Vec<(String, String, Option<String>)> = self
            .conn
            .query(format!(
                "SELECT ROUTINE_NAME, ROUTINE_TYPE, DEFINER FROM information_schema.ROUTINES \
                 WHERE ROUTINE_SCHEMA = {} AND ROUTINE_TYPE IN ('PROCEDURE','FUNCTION') \
                 ORDER BY ROUTINE_TYPE, ROUTINE_NAME",
                quote_str(self.db)
            ))
            .await
            .map_err(map_err)?;
        let mut count = 0;
        for (name, kind, definer) in &list {
            self.check_cancel()?;
            let ident = quote_ident(name);
            // Columnas: Procedure|Function, sql_mode, Create Procedure|Function, ...
            let Some((row, create)) = self
                .show_create(&format!("SHOW CREATE {kind} {ident}"), 2)
                .await?
            else {
                continue;
            };
            if create.is_empty() {
                // Sin privilegios suficientes el servidor devuelve NULL.
                return Err(EngineError::PermissionDenied(format!(
                    "cannot read definition of {kind} {name}"
                )));
            }
            let mode = row_text(&row, 1);
            let create = self.ddl(&create);
            self.objects.push(DumpObject {
                kind: kind.to_lowercase(),
                name: name.clone(),
                definition_sha256: sha256_hex(&create),
                definer: definer.clone(),
            });
            self.push_compound(
                &format!("{kind} {ident}"),
                &format!("DROP {kind} IF EXISTS {ident}"),
                &mode,
                &create,
            );
            self.out.maybe_flush().await?;
            count += 1;
        }
        Ok(count)
    }

    async fn dump_events(&mut self) -> Result<u64> {
        let list: Vec<(String, Option<String>)> = self
            .conn
            .query(format!(
                "SELECT EVENT_NAME, DEFINER FROM information_schema.EVENTS \
                 WHERE EVENT_SCHEMA = {} ORDER BY EVENT_NAME",
                quote_str(self.db)
            ))
            .await
            .map_err(map_err)?;
        let mut count = 0;
        for (name, definer) in &list {
            self.check_cancel()?;
            let ident = quote_ident(name);
            // Columnas: Event, sql_mode, time_zone, Create Event, ...
            let Some((row, create)) = self
                .show_create(&format!("SHOW CREATE EVENT {ident}"), 3)
                .await?
            else {
                continue;
            };
            let mode = row_text(&row, 1);
            let create = self.ddl(&create);
            self.objects.push(DumpObject {
                kind: "event".to_owned(),
                name: name.clone(),
                definition_sha256: sha256_hex(&create),
                definer: definer.clone(),
            });
            self.push_compound(
                &format!("Event {ident}"),
                &format!("DROP EVENT IF EXISTS {ident}"),
                &mode,
                &create,
            );
            self.out.maybe_flush().await?;
            count += 1;
        }
        Ok(count)
    }
}

/// Expression that reads a column without losing precision. The text protocol prints FLOAT
/// with 6 significant digits (`1234567` → `1234570`); as a DOUBLE it prints the exact value
/// of the float, which converts back to the same FLOAT on restore.
fn select_expr(column: &str, data_type: &str) -> String {
    let ident = quote_ident(column);
    if data_type.eq_ignore_ascii_case("float") {
        format!("{ident}+0e0")
    } else {
        ident
    }
}

fn row_text(row: &Row, idx: usize) -> String {
    match row.as_ref(idx) {
        Some(Value::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    }
}

/// Ordena las vistas para que una vista se cree después de las vistas a las
/// que referencia (búsqueda textual de `` `nombre` `` en su definición). Si hay
/// un ciclo, el resto se emite en orden alfabético.
fn order_views(mut pending: Vec<(String, String)>) -> Vec<(String, String)> {
    pending.sort_by(|a, b| a.0.cmp(&b.0));
    let mut ordered = Vec::with_capacity(pending.len());
    while !pending.is_empty() {
        let ready = pending.iter().position(|(name, def)| {
            pending
                .iter()
                .all(|(other, _)| other == name || !references(def, name, other))
        });
        let idx = ready.unwrap_or(0);
        ordered.push(pending.remove(idx));
    }
    ordered
}

fn references(definition: &str, own_name: &str, other: &str) -> bool {
    if own_name == other {
        return false;
    }
    let needle = quote_ident(other);
    // Se ignora la cabecera "VIEW `own` AS" para no confundirla con una referencia.
    let body = definition
        .find(" AS ")
        .map_or(definition, |i| &definition[i..]);
    // Solo cuenta como referencia a otra vista un identificador que no sea una columna
    // (`` `t`.`c` ``) ni un alias (`` AS `c` ``): si no, un alias que se llama como otra
    // vista crea una dependencia falsa y, con un ciclo, un orden de restauración inválido.
    body.match_indices(&needle).any(|(at, _)| {
        let before = &body[..at];
        let after = &body[at + needle.len()..];
        !before.ends_with('.')
            && !after.starts_with('.')
            && !before.to_ascii_uppercase().ends_with(" AS ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_ordering_respects_dependencies() {
        let defs = vec![
            (
                "a_top".to_owned(),
                "CREATE VIEW `a_top` AS select * from `b_mid`".to_owned(),
            ),
            (
                "b_mid".to_owned(),
                "CREATE VIEW `b_mid` AS select * from `c_base`".to_owned(),
            ),
            (
                "c_base".to_owned(),
                "CREATE VIEW `c_base` AS select * from `t`".to_owned(),
            ),
        ];
        let names: Vec<String> = order_views(defs).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["c_base", "b_mid", "a_top"]);
    }

    #[test]
    fn float_columns_are_read_as_double() {
        assert_eq!(select_expr("f", "float"), "`f`+0e0");
        assert_eq!(select_expr("d", "double"), "`d`");
        assert_eq!(select_expr("we`ird", "FLOAT"), "`we``ird`+0e0");
    }

    /// A column alias named like another view is not a dependency (it used to create a
    /// cycle that put `c` before `d`, and the restore stopped at `CREATE VIEW c`).
    #[test]
    fn column_aliases_are_not_view_dependencies() {
        let defs = vec![
            (
                "c".to_owned(),
                "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `c` AS select `d`.`c` AS `x` from `d`"
                    .to_owned(),
            ),
            (
                "d".to_owned(),
                "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `d` AS select `base`.`c` AS `c` from `base`"
                    .to_owned(),
            ),
        ];
        let names: Vec<String> = order_views(defs).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["d", "c"]);
        // Joins and qualified columns still count.
        assert!(references(
            "CREATE VIEW `v` AS select `a`.`x` AS `x` from (`a` join `b` on((`a`.`id` = `b`.`id`)))",
            "v",
            "b"
        ));
    }

    #[test]
    fn options_selection() {
        let opts = DumpOptions {
            tables: Some(vec!["a".into(), "b".into()]),
            exclude_tables: vec!["b".into()],
            exclude_data: vec!["a".into()],
            ..DumpOptions::default()
        };
        assert!(opts.selects("a"));
        assert!(!opts.selects("b"));
        assert!(!opts.selects("c"));
        assert!(!opts.dumps_data_of("a"));
        assert!(DumpOptions::default().dumps_data_of("a"));
    }

    #[test]
    fn estimate_skips_excluded_data() {
        let tables = vec![
            TableInfo {
                name: "big".into(),
                kind: TableKind::Table,
                rows_estimate: 10,
                data_bytes: 1_000_000,
                index_bytes: 0,
                engine: None,
                collation: None,
            },
            TableInfo {
                name: "logs".into(),
                kind: TableKind::Table,
                rows_estimate: 10,
                data_bytes: 5_000_000,
                index_bytes: 0,
                engine: None,
                collation: None,
            },
            TableInfo {
                name: "v".into(),
                kind: TableKind::View,
                rows_estimate: 0,
                data_bytes: 0,
                index_bytes: 0,
                engine: None,
                collation: None,
            },
        ];
        let opts = DumpOptions {
            exclude_data: vec!["logs".into()],
            ..DumpOptions::default()
        };
        assert_eq!(estimate_from_catalog(&tables, &opts), 1_000_000 + 3 * 4096);
    }

    #[tokio::test]
    async fn dump_honours_pre_cancelled_token() {
        let info = MySqlConnInfo::new("127.0.0.1", 1, "u", secrecy::SecretString::from("p"));
        let cancel = CancellationToken::new();
        cancel.cancel();
        let mut sink = tokio::io::sink();
        let err = dump(
            &info,
            "db",
            &DumpOptions::default(),
            &mut sink,
            &crate::common::NoProgress,
            &cancel,
        )
        .await
        .unwrap_err();
        assert!(err.is_cancelled());
    }

    #[tokio::test]
    async fn unreachable_server_is_transient() {
        // Puerto 1 en localhost: conexión rechazada.
        let info = MySqlConnInfo::new("127.0.0.1", 1, "u", secrecy::SecretString::from("p"));
        let err = probe(&info).await.unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }
}
