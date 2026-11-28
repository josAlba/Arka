//! The DDL of a dump: `CREATE TABLE` (columns, primary key, indexes), `CREATE INDEX` and
//! `ALTER TABLE … ADD CONSTRAINT` of PostgreSQL.
//!
//! `sqlparser` (MySQL or PostgreSQL dialect) parses the statement; if it cannot (a clause it
//! does not know), a tolerant parser of the column list takes over, so a conversion never
//! stops on an exotic table option.

use sqlparser::ast::{
    AlterTableOperation, ColumnOption, CreateIndex, Expr, IndexColumn, ObjectName, ObjectNamePart,
    Statement, TableConstraint,
};
use sqlparser::dialect::{Dialect, MySqlDialect, PostgreSqlDialect};
use sqlparser::parser::Parser;

/// Which dialect a dump speaks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqlDialect {
    MySql,
    Postgres,
}

impl SqlDialect {
    fn parser(self) -> Box<dyn Dialect> {
        match self {
            Self::MySql => Box::new(MySqlDialect {}),
            Self::Postgres => Box::new(PostgreSqlDialect {}),
        }
    }
}

/// A column of a `CREATE TABLE`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ColumnDef {
    pub name: String,
    /// The type as written (`bigint unsigned`, `numeric(12,2)`).
    pub type_text: String,
    pub nullable: bool,
    /// A computed column (`GENERATED ALWAYS AS (…)`): it has no values in the dump.
    pub generated: bool,
}

/// An index (or a unique constraint).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDef {
    pub name: String,
    pub columns: Vec<String>,
    pub unique: bool,
    /// Some key is an expression: SQLite does not get it.
    pub expression: bool,
}

/// A table: `(schema, name)`, columns, primary key and inline indexes (MySQL).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TableDef {
    pub schema: Option<String>,
    pub name: String,
    pub columns: Vec<ColumnDef>,
    pub primary_key: Vec<String>,
    pub indexes: Vec<IndexDef>,
    /// `sqlparser` could not parse it: the tolerant parser did.
    pub loose: bool,
}

fn object_name(name: &ObjectName) -> (Option<String>, String) {
    let parts: Vec<String> = name
        .0
        .iter()
        .filter_map(|p| match p {
            ObjectNamePart::Identifier(i) => Some(i.value.clone()),
            ObjectNamePart::Function(_) => None,
        })
        .collect();
    match parts.as_slice() {
        [] => (None, String::new()),
        [one] => (None, one.clone()),
        [.., schema, table] => (Some(schema.clone()), table.clone()),
    }
}

/// The column of an index key; `None` for an expression. MySQL prefix keys (`name(10)`)
/// index the column.
fn key_column(key: &IndexColumn) -> Option<String> {
    match &key.column.expr {
        Expr::Identifier(i) => Some(i.value.clone()),
        Expr::CompoundIdentifier(parts) => parts.last().map(|i| i.value.clone()),
        Expr::Function(f) => {
            let text = f.to_string();
            let (name, rest) = text.split_once('(')?;
            let arg = rest.trim_end_matches(')').trim();
            if arg.chars().all(|c| c.is_ascii_digit()) && !arg.is_empty() {
                Some(unquote(name.trim()))
            } else {
                None
            }
        }
        _ => None,
    }
}

fn keys(columns: &[IndexColumn]) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let mut expression = false;
    for c in columns {
        match key_column(c) {
            Some(name) => out.push(name),
            None => expression = true,
        }
    }
    (out, expression)
}

fn ident_name(i: Option<&sqlparser::ast::Ident>) -> String {
    i.map(|i| i.value.clone()).unwrap_or_default()
}

/// Parses a `CREATE TABLE`.
pub fn create_table(sql: &str, dialect: SqlDialect) -> Option<TableDef> {
    match Parser::parse_sql(&*dialect.parser(), sql) {
        Ok(statements) => {
            for statement in statements {
                if let Statement::CreateTable(ct) = statement {
                    return Some(from_ast(&ct));
                }
            }
            loose_create_table(sql)
        }
        Err(_) => loose_create_table(sql),
    }
}

fn from_ast(ct: &sqlparser::ast::CreateTable) -> TableDef {
    let (schema, name) = object_name(&ct.name);
    let mut def = TableDef {
        schema,
        name,
        ..TableDef::default()
    };
    for c in &ct.columns {
        let mut nullable = true;
        let mut generated = false;
        for o in &c.options {
            match &o.option {
                ColumnOption::NotNull => nullable = false,
                ColumnOption::PrimaryKey(_) => {
                    nullable = false;
                    def.primary_key.push(c.name.value.clone());
                }
                ColumnOption::Unique(_) => def.indexes.push(IndexDef {
                    name: format!("{}_{}_key", def.name, c.name.value),
                    columns: vec![c.name.value.clone()],
                    unique: true,
                    expression: false,
                }),
                ColumnOption::Generated {
                    generation_expr: Some(_),
                    ..
                } => generated = true,
                _ => {}
            }
        }
        def.columns.push(ColumnDef {
            name: c.name.value.clone(),
            type_text: c.data_type.to_string(),
            nullable,
            generated,
        });
    }
    for constraint in &ct.constraints {
        apply_constraint(&mut def, constraint);
    }
    def
}

fn apply_constraint(def: &mut TableDef, constraint: &TableConstraint) {
    match constraint {
        TableConstraint::PrimaryKey(pk) => {
            let (columns, _) = keys(&pk.columns);
            def.primary_key = columns;
        }
        TableConstraint::Unique(u) => {
            let (columns, expression) = keys(&u.columns);
            let name = u
                .index_name
                .as_ref()
                .or(u.name.as_ref())
                .map(|i| i.value.clone())
                .unwrap_or_else(|| columns.join("_"));
            def.indexes.push(IndexDef {
                name,
                columns,
                unique: true,
                expression,
            });
        }
        TableConstraint::Index(i) => {
            let (columns, expression) = keys(&i.columns);
            def.indexes.push(IndexDef {
                name: ident_name(i.name.as_ref()),
                columns,
                unique: false,
                expression,
            });
        }
        TableConstraint::FulltextOrSpatial(f) => {
            let (columns, _) = keys(&f.columns);
            def.indexes.push(IndexDef {
                name: ident_name(f.opt_index_name.as_ref()),
                columns,
                unique: false,
                // FULLTEXT and SPATIAL keys mean nothing to SQLite.
                expression: true,
            });
        }
        _ => {}
    }
}

/// A PostgreSQL `CREATE [UNIQUE] INDEX name ON table USING … (keys)`: `(schema, table)` and
/// the index.
pub fn create_index(
    sql: &str,
    dialect: SqlDialect,
) -> Option<((Option<String>, String), IndexDef)> {
    let statements = Parser::parse_sql(&*dialect.parser(), sql).ok()?;
    statements.into_iter().find_map(|s| match s {
        Statement::CreateIndex(CreateIndex {
            name,
            table_name,
            columns,
            unique,
            ..
        }) => {
            let (cols, expression) = keys(&columns);
            let name = name.map(|n| object_name(&n).1).unwrap_or_default();
            Some((
                object_name(&table_name),
                IndexDef {
                    name,
                    columns: cols,
                    unique,
                    expression,
                },
            ))
        }
        _ => None,
    })
}

/// What an `ALTER TABLE … ADD CONSTRAINT` of PostgreSQL adds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddedConstraint {
    PrimaryKey { name: String, columns: Vec<String> },
    Unique(IndexDef),
}

/// `ALTER TABLE [ONLY] t ADD CONSTRAINT …` → the table and the primary key or unique
/// constraint (others: `None`).
pub fn alter_table(
    sql: &str,
    dialect: SqlDialect,
) -> Option<((Option<String>, String), AddedConstraint)> {
    let statements = Parser::parse_sql(&*dialect.parser(), sql).ok()?;
    statements.into_iter().find_map(|s| match s {
        Statement::AlterTable(at) => {
            let table = object_name(&at.name);
            at.operations.iter().find_map(|op| match op {
                AlterTableOperation::AddConstraint {
                    constraint: TableConstraint::PrimaryKey(pk),
                    ..
                } => Some((
                    table.clone(),
                    AddedConstraint::PrimaryKey {
                        name: ident_name(pk.name.as_ref()),
                        columns: keys(&pk.columns).0,
                    },
                )),
                AlterTableOperation::AddConstraint {
                    constraint: TableConstraint::Unique(u),
                    ..
                } => {
                    let (columns, expression) = keys(&u.columns);
                    Some((
                        table.clone(),
                        AddedConstraint::Unique(IndexDef {
                            name: ident_name(u.name.as_ref()),
                            columns,
                            unique: true,
                            expression,
                        }),
                    ))
                }
                _ => None,
            })
        }
        _ => None,
    })
}

// --- Tolerant parser ---------------------------------------------------------------------------

/// Removes the quotes of an identifier (`` `a``b` `` → ``a`b``, `"x"` → `x`).
#[must_use]
pub fn unquote(raw: &str) -> String {
    let raw = raw.trim();
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 {
        let q = bytes[0];
        if matches!(q, b'`' | b'"' | b'[') {
            let close = if q == b'[' { ']' } else { char::from(q) };
            if raw.ends_with(close) {
                let inner = &raw[1..raw.len() - 1];
                return if q == b'[' {
                    inner.to_owned()
                } else {
                    inner.replace(&format!("{close}{close}"), &close.to_string())
                };
            }
        }
    }
    raw.to_owned()
}

/// Splits `text` at top-level `sep` (outside quotes and parentheses).
fn split_top(text: &str, sep: u8) -> Vec<&str> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut start = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = quote {
            if b == b'\\' && q == b'\'' {
                i += 2;
                continue;
            }
            if b == q {
                if bytes.get(i + 1) == Some(&q) {
                    i += 2;
                    continue;
                }
                quote = None;
            }
        } else {
            match b {
                b'\'' | b'"' | b'`' => quote = Some(b),
                b'(' => depth += 1,
                b')' => depth -= 1,
                _ if b == sep && depth == 0 => {
                    out.push(&text[start..i]);
                    start = i + 1;
                }
                _ => {}
            }
        }
        i += 1;
    }
    out.push(&text[start..]);
    out
}

/// The words of a definition at top level (quoted and parenthesised parts kept whole).
fn words(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    for (i, ch) in text.char_indices() {
        let b = bytes[i];
        if let Some(q) = quote {
            current.push(ch);
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => {
                quote = Some(b);
                current.push(ch);
            }
            b'(' => {
                depth += 1;
                current.push(ch);
            }
            b')' => {
                depth -= 1;
                current.push(ch);
            }
            _ if ch.is_whitespace() && depth == 0 => {
                if !current.is_empty() {
                    out.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(ch),
        }
    }
    if !current.is_empty() {
        out.push(current);
    }
    out
}

/// `(a, b(10), c)` → `[a, b, c]` and whether some key is an expression.
fn loose_keys(list: &str) -> (Vec<String>, bool) {
    let inner = list.trim().trim_start_matches('(').trim_end_matches(')');
    let mut expression = false;
    let mut out = Vec::new();
    for key in split_top(inner, b',') {
        let key = key.trim();
        let first = words(key).into_iter().next().unwrap_or_default();
        let name = first.split('(').next().unwrap_or("").to_owned();
        if name.is_empty() || first.starts_with('(') {
            expression = true;
        } else {
            out.push(unquote(&name));
        }
    }
    (out, expression)
}

const COLUMN_STOP: &[&str] = &[
    "NOT",
    "NULL",
    "DEFAULT",
    "AUTO_INCREMENT",
    "PRIMARY",
    "UNIQUE",
    "KEY",
    "COMMENT",
    "COLLATE",
    "CHARACTER",
    "CHARSET",
    "GENERATED",
    "AS",
    "ON",
    "REFERENCES",
    "CHECK",
    "CONSTRAINT",
    "INVISIBLE",
    "VISIBLE",
    "STORAGE",
    "COLUMN_FORMAT",
    "SRID",
    "VIRTUAL",
    "STORED",
    "PERSISTENT",
    "/*!80023",
];

/// The tolerant parser: the list between the first `(` and its `)`.
fn loose_create_table(sql: &str) -> Option<TableDef> {
    let open = sql.find('(')?;
    let head = &sql[..open];
    let name_raw = words(head).into_iter().last()?;
    let parts: Vec<String> = split_top(&name_raw, b'.')
        .into_iter()
        .map(unquote)
        .collect();
    let (schema, name) = match parts.as_slice() {
        [.., s, n] => (Some(s.clone()), n.clone()),
        [n] => (None, n.clone()),
        [] => return None,
    };
    // The matching parenthesis of the column list.
    let body_and_rest = &sql[open..];
    let mut depth = 0i32;
    let mut close = None;
    let mut quote: Option<u8> = None;
    for (i, b) in body_and_rest.bytes().enumerate() {
        if let Some(q) = quote {
            if b == q {
                quote = None;
            }
            continue;
        }
        match b {
            b'\'' | b'"' | b'`' => quote = Some(b),
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let body = &body_and_rest[1..close?];
    let mut def = TableDef {
        schema,
        name,
        loose: true,
        ..TableDef::default()
    };
    for item in split_top(body, b',') {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        let w = words(item);
        let upper: Vec<String> = w.iter().map(|x| x.to_ascii_uppercase()).collect();
        let first = upper.first().map(String::as_str).unwrap_or("");
        // `CONSTRAINT name …`.
        let (offset, constraint_name) = if first == "CONSTRAINT" {
            (2, w.get(1).map(|n| unquote(n)))
        } else {
            (0, None)
        };
        let kw = upper.get(offset).map(String::as_str).unwrap_or("");
        let keys_of = |from: usize| {
            w.iter()
                .skip(from)
                .find(|x| x.starts_with('('))
                .map(|x| loose_keys(x))
                .unwrap_or_default()
        };
        let index_name = |from: usize| {
            w.get(from)
                .filter(|x| !x.starts_with('(') && !x.eq_ignore_ascii_case("USING"))
                .map(|x| unquote(x))
        };
        match kw {
            "PRIMARY" => def.primary_key = keys_of(offset).0,
            "UNIQUE" => {
                let mut at = offset + 1;
                if upper.get(at).is_some_and(|x| x == "KEY" || x == "INDEX") {
                    at += 1;
                }
                let (columns, expression) = keys_of(offset);
                def.indexes.push(IndexDef {
                    name: index_name(at)
                        .or(constraint_name)
                        .unwrap_or_else(|| columns.join("_")),
                    columns,
                    unique: true,
                    expression,
                });
            }
            "KEY" | "INDEX" => {
                let (columns, expression) = keys_of(offset);
                def.indexes.push(IndexDef {
                    name: index_name(offset + 1).unwrap_or_default(),
                    columns,
                    unique: false,
                    expression,
                });
            }
            "FULLTEXT" | "SPATIAL" => {
                let (columns, _) = keys_of(offset);
                let at = if upper
                    .get(offset + 1)
                    .is_some_and(|x| x == "KEY" || x == "INDEX")
                {
                    offset + 2
                } else {
                    offset + 1
                };
                def.indexes.push(IndexDef {
                    name: index_name(at).unwrap_or_default(),
                    columns,
                    unique: false,
                    expression: true,
                });
            }
            "FOREIGN" | "CHECK" | "EXCLUDE" | "PERIOD" => {}
            _ => {
                let Some(col) = w.first() else { continue };
                let mut type_words = Vec::new();
                for (x, u) in w.iter().zip(upper.iter()).skip(1) {
                    if COLUMN_STOP.contains(&u.as_str()) {
                        break;
                    }
                    type_words.push(x.as_str());
                }
                let joined = upper.join(" ");
                let generated = joined.contains("GENERATED ALWAYS AS (")
                    || upper.iter().skip(1).any(|x| x == "AS")
                        && (joined.contains(" VIRTUAL")
                            || joined.contains(" STORED")
                            || joined.contains(" PERSISTENT"));
                let name = unquote(col);
                if joined.contains("PRIMARY KEY") {
                    def.primary_key.push(name.clone());
                }
                def.columns.push(ColumnDef {
                    name,
                    type_text: type_words.join(" "),
                    nullable: !joined.contains("NOT NULL") && !joined.contains("PRIMARY KEY"),
                    generated,
                });
            }
        }
    }
    Some(def)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MYSQL: &str = "CREATE TABLE `orders` (\n  `id` bigint unsigned NOT NULL AUTO_INCREMENT,\n  `customer_id` int NOT NULL,\n  `total` decimal(30,10) DEFAULT NULL,\n  `note` varchar(200) COLLATE utf8mb4_bin DEFAULT 'a,b',\n  `created_at` datetime NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,\n  `total2` decimal(30,10) GENERATED ALWAYS AS ((`total` * 2)) VIRTUAL,\n  PRIMARY KEY (`id`),\n  UNIQUE KEY `uq_note` (`note`(20)),\n  KEY `idx_customer` (`customer_id`,`created_at`),\n  FULLTEXT KEY `ft_note` (`note`),\n  CONSTRAINT `fk` FOREIGN KEY (`customer_id`) REFERENCES `customers` (`id`)\n) ENGINE=InnoDB AUTO_INCREMENT=7 DEFAULT CHARSET=utf8mb4 COLLATE=utf8mb4_0900_ai_ci";

    fn check_orders(def: &TableDef) {
        assert_eq!(def.name, "orders");
        let names: Vec<_> = def.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(
            names,
            ["id", "customer_id", "total", "note", "created_at", "total2"]
        );
        assert!(def.columns[0].type_text.to_lowercase().contains("bigint"));
        assert!(def.columns[0].type_text.to_lowercase().contains("unsigned"));
        assert!(!def.columns[0].nullable);
        assert!(def.columns[2].nullable);
        assert!(def.columns[5].generated);
        assert!(!def.columns[4].generated);
        assert_eq!(def.primary_key, ["id"]);
        let uq = def.indexes.iter().find(|i| i.name == "uq_note").unwrap();
        assert!(uq.unique);
        assert_eq!(uq.columns, ["note"]);
        let idx = def
            .indexes
            .iter()
            .find(|i| i.name == "idx_customer")
            .unwrap();
        assert_eq!(idx.columns, ["customer_id", "created_at"]);
        assert!(
            def.indexes
                .iter()
                .find(|i| i.name == "ft_note")
                .unwrap()
                .expression
        );
    }

    #[test]
    fn a_mysql_create_table_with_sqlparser() {
        let def = create_table(MYSQL, SqlDialect::MySql).unwrap();
        check_orders(&def);
    }

    #[test]
    fn the_tolerant_parser_reads_the_same_table() {
        let def = loose_create_table(MYSQL).unwrap();
        assert!(def.loose);
        check_orders(&def);
        // An option sqlparser does not know does not stop the conversion.
        let odd = "CREATE TABLE `t` (`a` int /*!80023 INVISIBLE */, `b` weird_type(3) NOT NULL) ENGINE=Aria PAGE_CHECKSUM=1 TRANSACTIONAL=1 WHATEVER=2";
        let def = create_table(odd, SqlDialect::MySql).unwrap();
        assert_eq!(def.columns.len(), 2);
        assert_eq!(def.columns[1].name, "b");
        assert!(!def.columns[1].nullable);
    }

    #[test]
    fn postgres_ddl() {
        let def = create_table(
            "CREATE TABLE public.items (\n    id integer NOT NULL,\n    tags text[],\n    price numeric(12,2),\n    seen timestamp with time zone DEFAULT now(),\n    ident bigint GENERATED ALWAYS AS IDENTITY\n)",
            SqlDialect::Postgres,
        )
        .unwrap();
        assert_eq!(def.schema.as_deref(), Some("public"));
        assert_eq!(def.name, "items");
        assert_eq!(def.columns[1].type_text.to_lowercase(), "text[]");
        assert_eq!(
            def.columns[3].type_text.to_lowercase(),
            "timestamp with time zone"
        );
        assert!(!def.columns[4].generated);
        let (table, constraint) = alter_table(
            "ALTER TABLE ONLY public.items ADD CONSTRAINT items_pkey PRIMARY KEY (id)",
            SqlDialect::Postgres,
        )
        .unwrap();
        assert_eq!(table, (Some("public".into()), "items".into()));
        assert_eq!(
            constraint,
            AddedConstraint::PrimaryKey {
                name: "items_pkey".into(),
                columns: vec!["id".into()]
            }
        );
        let (table, index) = create_index(
            "CREATE INDEX items_price_idx ON public.items USING btree (price, id)",
            SqlDialect::Postgres,
        )
        .unwrap();
        assert_eq!(table.1, "items");
        assert_eq!(index.columns, ["price", "id"]);
        assert!(!index.expression);
        let (_, index) = create_index(
            "CREATE UNIQUE INDEX items_lower ON public.items USING btree (lower((tags)::text))",
            SqlDialect::Postgres,
        )
        .unwrap();
        assert!(index.unique && index.expression);
    }
}
