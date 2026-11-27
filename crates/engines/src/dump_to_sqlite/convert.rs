//! The conversion itself (blocking thread): statements in → tables, rows and a report out.

use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap};
use std::path::Path;
use std::time::{Duration, Instant};

use rusqlite::types::Value;

use super::ddl::{self, AddedConstraint, IndexDef, SqlDialect, TableDef};
use super::types::{self, ColumnKind};
use super::values::{self, Literal, Quoting, decode_bytea};
use super::writer::{Writer, quote};
use super::{
    ColumnReport, ConversionReport, ConvertOptions, IndexReport, ObjectReport, TableReport,
};
use crate::common::{CancellationToken, EngineError, Progress, ProgressSink, Result};

/// How often the progress is reported.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
/// Rows between cancellation checks inside a statement.
const CHECK_EVERY: u64 = 2_000;

#[derive(Debug, Clone)]
struct ColPlan {
    name: String,
    kind: ColumnKind,
    /// No affinity: a value may be text where integers are expected.
    no_affinity: bool,
}

/// An `INSERT` statement and, per value of the dump, its column (`None`: not in the table).
type InsertPlan = (String, Vec<Option<usize>>);

struct Table {
    report: usize,
    /// Insertable columns (generated ones have no values), in order.
    columns: Vec<ColPlan>,
    /// `INSERT` sql and value positions by column list of the dump.
    inserts: HashMap<Option<Vec<String>>, InsertPlan>,
    full: bool,
    pending_indexes: Vec<IndexDef>,
    /// The unique index that keeps the primary key of PostgreSQL (added after the data).
    pk_index: Option<String>,
    warnings: BTreeSet<String>,
}

pub(crate) struct Converter<'a> {
    dialect: SqlDialect,
    opts: &'a ConvertOptions,
    progress: &'a dyn ProgressSink,
    cancel: &'a CancellationToken,
    writer: Writer,
    report: ConversionReport,
    tables: HashMap<String, Table>,
    /// Enum types of PostgreSQL (`CREATE TYPE … AS ENUM`).
    enums: Vec<String>,
    /// The table of the current `COPY` and its column list.
    copy: Option<(String, Option<Vec<String>>)>,
    copy_fields: Vec<Option<Vec<u8>>>,
    /// Last section marker of a MySQL dump (`Temporary view structure` stand-ins).
    marker: String,
    rows_total: u64,
    current: Option<String>,
    bytes: u64,
    last_report: Instant,
    since_check: u64,
    values: Vec<Value>,
}

/// `display_name` of PostgreSQL: `orders` in `public`, else `schema.orders`.
fn pg_name(schema: Option<&str>, name: &str) -> String {
    match schema {
        Some(s) if s != "public" => format!("{s}.{name}"),
        _ => name.to_owned(),
    }
}

/// Removes the executable comment wrappers of MySQL (`/*!50001 … */`, `/*M!100100 … */`).
fn strip_exec_comments(sql: &str) -> String {
    let bytes = sql.as_bytes();
    let mut out = String::with_capacity(sql.len());
    let mut i = 0;
    let mut depth = 0u32;
    let mut quote: Option<u8> = None;
    let mut start = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && q != b'`' {
                i += 2;
                continue;
            }
            if b == q {
                quote = None;
            }
            i += 1;
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => quote = Some(b),
            b'/' if bytes[i..].starts_with(b"/*!") || bytes[i..].starts_with(b"/*M!") => {
                out.push_str(&sql[start..i]);
                i += if bytes[i + 2] == b'M' { 4 } else { 3 };
                while i < bytes.len() && bytes[i].is_ascii_digit() {
                    i += 1;
                }
                depth += 1;
                start = i;
                continue;
            }
            b'*' if depth > 0 && bytes.get(i + 1) == Some(&b'/') => {
                out.push_str(&sql[start..i]);
                i += 2;
                depth -= 1;
                start = i;
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    out.push_str(&sql[start.min(sql.len())..]);
    out
}

/// The kind and name of a `CREATE … VIEW | TRIGGER | PROCEDURE | FUNCTION | EVENT | TYPE`.
fn object_of(sql: &str) -> Option<(&'static str, String)> {
    let mut tokens = sql.split_whitespace();
    if !tokens.next()?.eq_ignore_ascii_case("CREATE") {
        return None;
    }
    for _ in 0..12 {
        let token = tokens.next()?;
        let upper = token.to_ascii_uppercase();
        let kind = match upper.as_str() {
            "VIEW" => "view",
            "TRIGGER" => "trigger",
            "PROCEDURE" => "procedure",
            "FUNCTION" => "function",
            "EVENT" => "event",
            "TYPE" => "type",
            "AGGREGATE" => "function",
            _ => continue,
        };
        let mut name = tokens.next()?;
        if name.eq_ignore_ascii_case("IF") {
            // IF NOT EXISTS
            tokens.next();
            tokens.next();
            name = tokens.next()?;
        }
        let name = name.split('(').next().unwrap_or(name);
        let last = name.rsplit('.').next().unwrap_or(name);
        return Some((kind, ddl::unquote(last)));
    }
    None
}

fn parse_i64(text: &str) -> Option<i64> {
    text.trim().parse().ok()
}

/// The value of an integer that may not fit (`BIGINT UNSIGNED`): exact text in a column
/// without affinity.
fn integer_value(text: &str, no_affinity: bool) -> Value {
    if let Some(i) = parse_i64(text) {
        return Value::Integer(i);
    }
    if let Ok(f) = text.trim().parse::<f64>()
        && (!no_affinity || text.contains(['.', 'e', 'E']))
    {
        return real(f, text);
    }
    Value::Text(text.trim().to_owned())
}

fn real(f: f64, text: &str) -> Value {
    if f.is_nan() {
        // SQLite has no NaN (it would become NULL).
        Value::Text(text.trim().to_owned())
    } else {
        Value::Real(f)
    }
}

fn bits_value(bytes: &[u8]) -> Value {
    let mut n: u128 = 0;
    for b in bytes.iter().skip_while(|b| **b == 0) {
        n = (n << 8) | u128::from(*b);
        if n > u128::from(u64::MAX) {
            return Value::Blob(bytes.to_vec());
        }
    }
    i64::try_from(n).map_or_else(|_| Value::Text(n.to_string()), Value::Integer)
}

impl<'a> Converter<'a> {
    pub(crate) fn new(
        dialect: SqlDialect,
        target: &Path,
        opts: &'a ConvertOptions,
        progress: &'a dyn ProgressSink,
        cancel: &'a CancellationToken,
    ) -> Result<Self> {
        Ok(Self {
            dialect,
            opts,
            progress,
            cancel,
            writer: Writer::create(target)?,
            report: ConversionReport::default(),
            tables: HashMap::new(),
            enums: Vec::new(),
            copy: None,
            copy_fields: Vec::new(),
            marker: String::new(),
            rows_total: 0,
            current: None,
            bytes: 0,
            last_report: Instant::now(),
            since_check: 0,
            values: Vec::new(),
        })
    }

    pub(crate) fn set_bytes(&mut self, bytes: u64) {
        self.bytes = bytes;
        if self.last_report.elapsed() >= PROGRESS_EVERY {
            self.report_progress();
        }
    }

    fn report_progress(&mut self) {
        self.last_report = Instant::now();
        self.progress.report(Progress {
            bytes_done: self.bytes,
            bytes_total: None,
            items_done: self.rows_total,
            items_total: None,
            current_item: self.current.clone(),
        });
    }

    fn check(&self) -> Result<()> {
        if self.cancel.is_cancelled() {
            Err(EngineError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// A line comment between statements of a MySQL dump (its section markers).
    pub(crate) fn comment(&mut self, text: &str) {
        if text.starts_with("Table structure")
            || text.starts_with("Temporary")
            || text.starts_with("Final view")
            || text.starts_with("View structure")
        {
            text.clone_into(&mut self.marker);
        }
    }

    // --- Tables ------------------------------------------------------------------------------

    fn create_table(&mut self, sql: &str) -> Result<()> {
        let Some(def) = ddl::create_table(sql, self.dialect) else {
            self.report.warnings.push(format!(
                "No se pudo leer una definición de tabla: {}",
                head(sql)
            ));
            return Ok(());
        };
        let name = match self.dialect {
            SqlDialect::MySql => def.name.clone(),
            SqlDialect::Postgres => pg_name(def.schema.as_deref(), &def.name),
        };
        if self.dialect == SqlDialect::MySql && self.marker.starts_with("Temporary") {
            // mysqldump writes a stand-in table for each view; the view comes later.
            return Ok(());
        }
        if !self.opts.selects(&name) || self.tables.contains_key(&name) {
            return Ok(());
        }
        self.check()?;
        self.define(name, &def, sql)
    }

    fn define(&mut self, name: String, def: &TableDef, sql: &str) -> Result<()> {
        let mut columns = Vec::new();
        let mut reports = Vec::new();
        let mut warnings = BTreeSet::new();
        if def.loose {
            warnings.insert("Definición leída con el analizador tolerante".to_owned());
        }
        for c in &def.columns {
            let tr = match self.dialect {
                SqlDialect::MySql => types::mysql(&c.type_text),
                SqlDialect::Postgres => types::postgres(&c.type_text, &self.enums),
            };
            let pk = def.primary_key.iter().any(|p| p == &c.name);
            reports.push(ColumnReport {
                name: c.name.clone(),
                original_type: c.type_text.clone(),
                sqlite_type: tr.sqlite.to_owned(),
                kind: tr.kind,
                nullable: c.nullable && !pk,
                primary_key: pk,
            });
            if c.generated {
                warnings.insert(format!(
                    "La columna generada `{}` no tiene valores en el volcado (la calcula el servidor)",
                    c.name
                ));
                continue;
            }
            columns.push(ColPlan {
                name: c.name.clone(),
                kind: tr.kind,
                no_affinity: tr.sqlite.is_empty(),
            });
        }
        if columns.is_empty() {
            return Ok(());
        }
        let mut ddl = format!("CREATE TABLE {} (", quote(&name));
        for (i, c) in columns.iter().enumerate() {
            if i > 0 {
                ddl.push_str(", ");
            }
            let sqlite = reports
                .iter()
                .find(|r| r.name == c.name)
                .map_or("", |r| r.sqlite_type.as_str());
            ddl.push_str(&quote(&c.name));
            if !sqlite.is_empty() {
                ddl.push(' ');
                ddl.push_str(sqlite);
            }
        }
        let pk: Vec<&String> = def
            .primary_key
            .iter()
            .filter(|p| columns.iter().any(|c| &c.name == *p))
            .collect();
        if !pk.is_empty() {
            ddl.push_str(", PRIMARY KEY (");
            ddl.push_str(&pk.iter().map(|p| quote(p)).collect::<Vec<_>>().join(", "));
            ddl.push(')');
        }
        ddl.push(')');
        self.writer.execute(&ddl)?;
        let index = self.report.tables.len();
        self.report.tables.push(TableReport {
            name: name.clone(),
            columns: reports,
            primary_key: def.primary_key.clone(),
            indexes: Vec::new(),
            rows: 0,
            sampled: false,
            create_sql: sql.trim().to_owned(),
            warnings: Vec::new(),
        });
        self.tables.insert(
            name,
            Table {
                report: index,
                columns,
                inserts: HashMap::new(),
                full: false,
                pending_indexes: def.indexes.clone(),
                pk_index: None,
                warnings,
            },
        );
        Ok(())
    }

    // --- Rows -------------------------------------------------------------------------------

    /// The `INSERT` sql and the positions of the dump's columns in it.
    fn plan_insert(
        table_name: &str,
        table: &mut Table,
        columns: Option<&[String]>,
    ) -> (String, Vec<Option<usize>>) {
        let key = columns.map(<[String]>::to_vec);
        if let Some(plan) = table.inserts.get(&key) {
            return plan.clone();
        }
        let (names, positions): (Vec<String>, Vec<Option<usize>>) = match columns {
            Some(cols) => {
                let mut names = Vec::new();
                let positions = cols
                    .iter()
                    .map(|c| {
                        table
                            .columns
                            .iter()
                            .position(|p| &p.name == c)
                            .inspect(|i| names.push(table.columns[*i].name.clone()))
                    })
                    .collect();
                for c in cols {
                    if !table.columns.iter().any(|p| &p.name == c) {
                        table
                            .warnings
                            .insert(format!("La columna `{c}` del volcado no está en la tabla"));
                    }
                }
                (names, positions)
            }
            None => (
                table.columns.iter().map(|c| c.name.clone()).collect(),
                (0..table.columns.len()).map(Some).collect(),
            ),
        };
        let sql = format!(
            "INSERT INTO {} ({}) VALUES ({})",
            quote(table_name),
            names
                .iter()
                .map(|n| quote(n))
                .collect::<Vec<_>>()
                .join(", "),
            vec!["?"; names.len()].join(", ")
        );
        let plan = (sql, positions);
        table.inserts.insert(key, plan.clone());
        plan
    }

    fn begin_rows(&mut self, name: &str) {
        if self.current.as_deref() != Some(name) {
            self.current = Some(name.to_owned());
            self.report_progress();
        }
    }

    /// One row of literals (an `INSERT`). `false` when the table is full (sample).
    fn insert_literals(
        &mut self,
        name: &str,
        sql: &str,
        positions: &[Option<usize>],
        row: &[Literal<'_>],
    ) -> Result<bool> {
        let Some(table) = self.tables.get_mut(name) else {
            return Ok(false);
        };
        self.values.clear();
        for (i, lit) in row.iter().enumerate() {
            let Some(Some(col)) = positions.get(i) else {
                continue;
            };
            let plan = &table.columns[*col];
            self.values
                .push(literal_value(lit, plan, &mut table.warnings));
        }
        let inserted = self.writer.insert(sql, &self.values)?;
        self.after_row(name, inserted)
    }

    fn after_row(&mut self, name: &str, inserted: bool) -> Result<bool> {
        let Some(table) = self.tables.get_mut(name) else {
            return Ok(false);
        };
        let report = &mut self.report.tables[table.report];
        if inserted {
            report.rows += 1;
            self.rows_total += 1;
        } else {
            table
                .warnings
                .insert("Filas con la clave primaria repetida: se conservó la primera".to_owned());
        }
        let full = self
            .opts
            .sample_rows
            .is_some_and(|limit| report.rows >= limit);
        if full {
            table.full = true;
        }
        self.since_check += 1;
        if self.since_check >= CHECK_EVERY {
            self.since_check = 0;
            self.check()?;
            if self.last_report.elapsed() >= PROGRESS_EVERY {
                self.report_progress();
            }
        }
        Ok(!full)
    }

    fn mark_sampled(&mut self, name: &str) {
        if let Some(t) = self.tables.get(name) {
            self.report.tables[t.report].sampled = true;
        }
    }

    fn insert_statement(&mut self, stmt: &[u8], quoting: Quoting) -> Result<()> {
        let Some(head) = values::insert_head(stmt) else {
            return Ok(());
        };
        let name = match self.dialect {
            SqlDialect::MySql => head.table.clone(),
            SqlDialect::Postgres => pg_name(head.schema.as_deref(), &head.table),
        };
        let Some(table) = self.tables.get_mut(&name) else {
            return Ok(());
        };
        if table.full {
            self.mark_sampled(&name);
            return Ok(());
        }
        let (sql, positions) = Self::plan_insert(&name, table, head.columns.as_deref());
        self.begin_rows(&name);
        let mut error = None;
        let mut stopped = false;
        let parsed = values::rows(stmt, head.values_at, quoting, |row| {
            match self.insert_literals(&name, &sql, &positions, row) {
                Ok(true) => Ok(true),
                Ok(false) => {
                    stopped = true;
                    Ok(false)
                }
                Err(e) => {
                    error = Some(e);
                    Ok(false)
                }
            }
        });
        if let Some(e) = error {
            return Err(e);
        }
        if let Err(e) = parsed {
            self.report
                .warnings
                .push(format!("Filas de `{name}` que no se pudieron leer: {e}"));
        }
        if stopped && self.tables.get(&name).is_some_and(|t| t.full) {
            // More rows may follow in this statement or the next ones.
            self.mark_sampled(&name);
        }
        Ok(())
    }

    // --- MySQL ------------------------------------------------------------------------------

    pub(crate) fn mysql_statement(&mut self, stmt: &[u8]) -> Result<()> {
        self.check()?;
        let start = stmt
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .unwrap_or(stmt.len());
        let head: Vec<u8> = stmt[start..stmt.len().min(start + 8)].to_ascii_uppercase();
        if head.starts_with(b"INSERT") || head.starts_with(b"REPLACE") {
            return self.insert_statement(&stmt[start..], Quoting::MySql);
        }
        if !head.starts_with(b"CREATE") && !head.starts_with(b"/*!") {
            return Ok(());
        }
        let text = strip_exec_comments(&String::from_utf8_lossy(stmt));
        let text = text.trim();
        let upper: String = text
            .chars()
            .take(64)
            .collect::<String>()
            .to_ascii_uppercase();
        if upper.starts_with("CREATE TABLE") || upper.starts_with("CREATE TEMPORARY TABLE") {
            return self.create_table(text);
        }
        if let Some((kind, name)) = object_of(text) {
            self.object(kind, name, text);
        }
        Ok(())
    }

    fn object(&mut self, kind: &str, name: String, sql: &str) {
        // mysqldump writes views twice (a stand-in, then the view): keep the last one.
        self.report
            .objects
            .retain(|o| !(o.kind == kind && o.name == name));
        self.report.objects.push(ObjectReport {
            kind: kind.to_owned(),
            name,
            sql: sql.trim().to_owned(),
        });
    }

    // --- PostgreSQL -------------------------------------------------------------------------

    pub(crate) fn pg_statement(&mut self, stmt: &str) -> Result<()> {
        self.check()?;
        let upper: String = stmt
            .chars()
            .take(80)
            .collect::<String>()
            .to_ascii_uppercase();
        let upper = upper.trim_start();
        if upper.starts_with("INSERT") {
            return self.insert_statement(stmt.as_bytes(), Quoting::Standard);
        }
        if upper.starts_with("COPY ") {
            self.begin_copy(stmt);
            return Ok(());
        }
        if upper.starts_with("CREATE TABLE") || upper.starts_with("CREATE UNLOGGED TABLE") {
            if upper.contains(" PARTITION OF ") {
                return Ok(());
            }
            return self.create_table(stmt);
        }
        if upper.starts_with("CREATE INDEX") || upper.starts_with("CREATE UNIQUE INDEX") {
            if let Some(((schema, table), mut index)) = ddl::create_index(stmt, self.dialect) {
                let name = pg_name(schema.as_deref(), &table);
                index.name = pg_name(schema.as_deref(), &index.name);
                if let Some(t) = self.tables.get_mut(&name) {
                    t.pending_indexes.push(index);
                }
            }
            return Ok(());
        }
        if upper.starts_with("ALTER TABLE") && upper.contains("ADD CONSTRAINT")
            || upper.starts_with("ALTER TABLE ONLY")
        {
            if let Some(((schema, table), constraint)) = ddl::alter_table(stmt, self.dialect) {
                let name = pg_name(schema.as_deref(), &table);
                self.pg_constraint(&name, schema.as_deref(), constraint);
            }
            return Ok(());
        }
        if upper.starts_with("CREATE TYPE") && stmt.to_ascii_uppercase().contains("AS ENUM") {
            if let Some((_, name)) = object_of(stmt) {
                self.enums.push(name.clone());
                self.object("type", name, stmt);
            }
            return Ok(());
        }
        if upper.starts_with("CREATE")
            && let Some((kind, name)) = object_of(stmt)
            && kind != "type"
        {
            self.object(kind, name, stmt);
        }
        Ok(())
    }

    fn pg_constraint(&mut self, table: &str, schema: Option<&str>, constraint: AddedConstraint) {
        let Some(t) = self.tables.get_mut(table) else {
            return;
        };
        match constraint {
            AddedConstraint::PrimaryKey { name, columns } => {
                let report = &mut self.report.tables[t.report];
                report.primary_key.clone_from(&columns);
                for c in &mut report.columns {
                    if columns.contains(&c.name) {
                        c.primary_key = true;
                        c.nullable = false;
                    }
                }
                // SQLite cannot add a primary key later: a unique index keeps it.
                t.pk_index = Some(pg_name(schema, &name));
                t.pending_indexes.insert(
                    0,
                    IndexDef {
                        name: pg_name(schema, &name),
                        columns,
                        unique: true,
                        expression: false,
                    },
                );
            }
            AddedConstraint::Unique(mut index) => {
                index.name = pg_name(schema, &index.name);
                t.pending_indexes.push(index);
            }
        }
    }

    fn begin_copy(&mut self, stmt: &str) {
        // COPY schema.table (a, b) FROM stdin
        let body = stmt.trim_start()[5..].trim();
        let (target, rest) = match body.find(['(', ' ']) {
            Some(i) => (&body[..i], &body[i..]),
            None => (body, ""),
        };
        let parts: Vec<String> = target.split('.').map(ddl::unquote).collect();
        let name = match parts.as_slice() {
            [s, n] => pg_name(Some(s), n),
            [n] => n.clone(),
            _ => String::new(),
        };
        let rest = rest.trim();
        let columns = rest.strip_prefix('(').and_then(|r| {
            let close = r.find(')')?;
            Some(r[..close].split(',').map(ddl::unquote).collect::<Vec<_>>())
        });
        if self.tables.contains_key(&name) {
            self.begin_rows(&name);
        }
        self.copy = Some((name, columns));
    }

    pub(crate) fn copy_line(&mut self, line: &[u8]) -> Result<()> {
        let Some((name, columns)) = self.copy.clone() else {
            return Ok(());
        };
        let Some(table) = self.tables.get_mut(&name) else {
            return Ok(());
        };
        if table.full {
            self.mark_sampled(&name);
            return Ok(());
        }
        let (sql, positions) = Self::plan_insert(&name, table, columns.as_deref());
        values::copy_fields(line, &mut self.copy_fields);
        self.values.clear();
        for (i, field) in self.copy_fields.iter().enumerate() {
            let Some(Some(col)) = positions.get(i) else {
                continue;
            };
            let plan = &table.columns[*col];
            self.values.push(match field {
                None => Value::Null,
                Some(raw) => text_value(raw, plan, &mut table.warnings),
            });
        }
        let inserted = self.writer.insert(&sql, &self.values)?;
        self.after_row(&name, inserted)?;
        Ok(())
    }

    pub(crate) fn copy_end(&mut self) {
        self.copy = None;
    }

    // --- End --------------------------------------------------------------------------------

    pub(crate) fn finish(mut self) -> Result<ConversionReport> {
        self.check()?;
        self.current = None;
        let mut statements = Vec::new();
        let mut owners = Vec::new();
        let mut names = std::collections::HashSet::new();
        let mut tables: Vec<(String, Table)> =
            std::mem::take(&mut self.tables).into_iter().collect();
        tables.sort_by_key(|(_, t)| t.report);
        for (name, t) in &tables {
            let report = &mut self.report.tables[t.report];
            for index in &t.pending_indexes {
                let is_pk = t.pk_index.as_ref() == Some(&index.name);
                let wanted = is_pk || self.opts.create_indexes;
                let columns_ok = !index.columns.is_empty()
                    && index
                        .columns
                        .iter()
                        .all(|c| t.columns.iter().any(|p| &p.name == c));
                let sqlite_name = match self.dialect {
                    SqlDialect::MySql => format!("{name}.{}", index.name),
                    SqlDialect::Postgres => index.name.clone(),
                };
                let create =
                    wanted && !index.expression && columns_ok && names.insert(sqlite_name.clone());
                report.indexes.push(IndexReport {
                    name: index.name.clone(),
                    columns: index.columns.clone(),
                    unique: index.unique,
                    created: create,
                });
                if create {
                    statements.push((
                        t.report,
                        format!(
                            "CREATE {}INDEX {} ON {} ({})",
                            if index.unique { "UNIQUE " } else { "" },
                            quote(&sqlite_name),
                            quote(name),
                            index
                                .columns
                                .iter()
                                .map(|c| quote(c))
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                    ));
                    owners.push((t.report, report.indexes.len() - 1));
                }
            }
            report.warnings = t.warnings.iter().cloned().collect();
            if report.sampled {
                report.warnings.push(format!(
                    "Muestra: solo las primeras {} filas",
                    self.opts.sample_rows.unwrap_or(0)
                ));
            }
        }
        let sql: Vec<String> = statements.iter().map(|(_, s)| s.clone()).collect();
        let outcomes = self.writer.finish(&sql)?;
        for ((table, index), outcome) in owners.into_iter().zip(outcomes) {
            if let Err(e) = outcome {
                let report = &mut self.report.tables[table];
                report.indexes[index].created = false;
                report.warnings.push(format!(
                    "Índice `{}` no creado: {e}",
                    report.indexes[index].name
                ));
            }
        }
        self.report.bytes_read = self.bytes;
        self.progress.report(Progress {
            bytes_done: self.bytes,
            bytes_total: None,
            items_done: self.rows_total,
            items_total: None,
            current_item: None,
        });
        Ok(self.report)
    }
}

fn head(sql: &str) -> String {
    sql.chars().take(60).collect()
}

/// Text that must be UTF-8; otherwise kept as BLOB with a warning.
fn text_or_blob(bytes: Cow<'_, [u8]>, column: &str, warnings: &mut BTreeSet<String>) -> Value {
    match String::from_utf8(bytes.into_owned()) {
        Ok(s) => Value::Text(s),
        Err(e) => {
            warnings.insert(format!(
                "Valores de `{column}` que no son UTF-8: guardados como BLOB"
            ));
            Value::Blob(e.into_bytes())
        }
    }
}

/// A literal of an `INSERT` for a column.
fn literal_value(lit: &Literal<'_>, col: &ColPlan, warnings: &mut BTreeSet<String>) -> Value {
    use ColumnKind as K;
    match lit {
        Literal::Null => Value::Null,
        Literal::Bool(b) => Value::Integer(i64::from(*b)),
        Literal::Number(text) => match col.kind {
            K::Integer | K::Boolean | K::Bit => integer_value(text, col.no_affinity),
            K::Real => text
                .trim()
                .parse::<f64>()
                .map_or_else(|_| Value::Text((*text).to_owned()), |f| real(f, text)),
            _ => Value::Text((*text).to_owned()),
        },
        Literal::Str(bytes) => match col.kind {
            K::Binary => Value::Blob(bytes.to_vec()),
            K::Integer | K::Boolean => {
                let s = String::from_utf8_lossy(bytes);
                integer_value(&s, col.no_affinity)
            }
            K::Real => {
                let s = String::from_utf8_lossy(bytes);
                s.trim()
                    .parse::<f64>()
                    .map_or_else(|_| Value::Text(s.clone().into_owned()), |f| real(f, &s))
            }
            K::Date | K::DateTime => {
                let v = text_or_blob(bytes.clone(), &col.name, warnings);
                if let Value::Text(t) = &v
                    && t.starts_with("0000-00-00")
                {
                    warnings.insert(format!(
                        "Fechas cero en `{}`: se conservan como texto",
                        col.name
                    ));
                }
                v
            }
            _ => text_or_blob(bytes.clone(), &col.name, warnings),
        },
        Literal::Hex(bytes) => match col.kind {
            K::Binary | K::Other => Value::Blob(bytes.clone()),
            K::Bit | K::Integer | K::Boolean => bits_value(bytes),
            _ => text_or_blob(Cow::Borrowed(bytes), &col.name, warnings),
        },
        Literal::Bits(bytes) => match col.kind {
            K::Binary => Value::Blob(bytes.clone()),
            _ => bits_value(bytes),
        },
    }
}

/// A field of a `COPY` (text) for a column.
fn text_value(raw: &[u8], col: &ColPlan, warnings: &mut BTreeSet<String>) -> Value {
    use ColumnKind as K;
    match col.kind {
        K::Binary => Value::Blob(decode_bytea(raw)),
        K::Boolean => match raw {
            b"t" | b"true" => Value::Integer(1),
            b"f" | b"false" => Value::Integer(0),
            _ => text_or_blob(Cow::Borrowed(raw), &col.name, warnings),
        },
        K::Integer => {
            let s = String::from_utf8_lossy(raw);
            integer_value(&s, col.no_affinity)
        }
        K::Real => {
            let s = String::from_utf8_lossy(raw);
            s.parse::<f64>()
                .map_or_else(|_| Value::Text(s.clone().into_owned()), |f| real(f, &s))
        }
        _ => text_or_blob(Cow::Borrowed(raw), &col.name, warnings),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executable_comments_are_unwrapped() {
        assert_eq!(
            strip_exec_comments(
                "/*!50001 CREATE ALGORITHM=UNDEFINED */ /*!50013 SQL SECURITY DEFINER */ /*!50001 VIEW `v` AS select '/*!x' AS `a` */"
            ),
            " CREATE ALGORITHM=UNDEFINED   SQL SECURITY DEFINER   VIEW `v` AS select '/*!x' AS `a` "
        );
        assert_eq!(
            object_of(
                "CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `shop`.`v` AS select 1"
            ),
            Some(("view", "v".to_owned()))
        );
        assert_eq!(
            object_of("CREATE DEFINER=`root`@`%` PROCEDURE `p`(IN x int) BEGIN END"),
            Some(("procedure", "p".to_owned()))
        );
        assert_eq!(
            object_of("CREATE OR REPLACE FUNCTION public.f() RETURNS trigger"),
            Some(("function", "f".to_owned()))
        );
        assert_eq!(object_of("CREATE TABLE t (a int)"), None);
    }

    #[test]
    fn values_by_kind() {
        let mut w = BTreeSet::new();
        let col = |kind, no_affinity| ColPlan {
            name: "c".into(),
            kind,
            no_affinity,
        };
        assert_eq!(
            literal_value(
                &Literal::Number("18446744073709551615"),
                &col(ColumnKind::Integer, true),
                &mut w
            ),
            Value::Text("18446744073709551615".into())
        );
        assert_eq!(
            literal_value(
                &Literal::Number("-5"),
                &col(ColumnKind::Integer, false),
                &mut w
            ),
            Value::Integer(-5)
        );
        assert_eq!(
            literal_value(
                &Literal::Hex(vec![0x01, 0x00]),
                &col(ColumnKind::Bit, false),
                &mut w
            ),
            Value::Integer(256)
        );
        assert_eq!(
            literal_value(
                &Literal::Hex(vec![0xff; 8]),
                &col(ColumnKind::Bit, true),
                &mut w
            ),
            Value::Text("18446744073709551615".into())
        );
        assert_eq!(
            literal_value(
                &Literal::Str(Cow::Borrowed(b"")),
                &col(ColumnKind::Binary, false),
                &mut w
            ),
            Value::Blob(vec![])
        );
        assert_eq!(
            literal_value(
                &Literal::Str(Cow::Borrowed(b"0000-00-00 00:00:00")),
                &col(ColumnKind::DateTime, false),
                &mut w
            ),
            Value::Text("0000-00-00 00:00:00".into())
        );
        assert!(w.iter().any(|x| x.contains("Fechas cero")));
        assert_eq!(
            literal_value(
                &Literal::Number("12345678901234567890.1234567890"),
                &col(ColumnKind::Decimal, false),
                &mut w
            ),
            Value::Text("12345678901234567890.1234567890".into())
        );
        assert_eq!(
            text_value(b"t", &col(ColumnKind::Boolean, false), &mut w),
            Value::Integer(1)
        );
        assert_eq!(
            text_value(b"\\x00ff", &col(ColumnKind::Binary, false), &mut w),
            Value::Blob(vec![0, 255])
        );
        assert_eq!(
            text_value(b"NaN", &col(ColumnKind::Real, false), &mut w),
            Value::Text("NaN".into())
        );
        assert_eq!(
            literal_value(
                &Literal::Str(Cow::Borrowed(&[0xff, 0xfe])),
                &col(ColumnKind::Text, false),
                &mut w
            ),
            Value::Blob(vec![0xff, 0xfe])
        );
    }
}
