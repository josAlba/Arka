#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use rusqlite::types::Value;

use super::*;
use crate::common::{NoProgress, Progress};

const MYSQL_DUMP: &str = r#"-- Arka MySQL dump
/*!40101 SET @OLD_CHARACTER_SET_CLIENT=@@CHARACTER_SET_CLIENT */;
SET NAMES utf8mb4;

--
-- Table structure for table `customers`
--

DROP TABLE IF EXISTS `customers`;
CREATE TABLE `customers` (
  `id` bigint unsigned NOT NULL AUTO_INCREMENT,
  `name` varchar(100) NOT NULL,
  `price` decimal(30,10) DEFAULT NULL,
  `born` datetime DEFAULT '0000-00-00 00:00:00',
  `flags` bit(10) DEFAULT NULL,
  `photo` blob,
  `meta` json DEFAULT NULL,
  `kind` enum('a','b') DEFAULT 'a',
  PRIMARY KEY (`id`),
  KEY `idx_name` (`name`(10))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

--
-- Dumping data for table `customers`
--

INSERT INTO `customers` (`id`,`name`,`price`,`born`,`flags`,`photo`,`meta`,`kind`) VALUES (1,'Ana \'la\' 🚀','12345678901234567890.1234567890','0000-00-00 00:00:00',0x0155,0x00FF10,'{\"a\": \"b\\n\"}','b'),(18446744073709551615,'Luis;\n',NULL,'2024-02-29 10:00:00',NULL,'',NULL,'a');
INSERT INTO `customers` (`id`,`name`,`price`,`born`,`flags`,`photo`,`meta`,`kind`) VALUES (3,'Eva',NULL,NULL,NULL,NULL,NULL,NULL);

--
-- Table structure for table `logs`
--

CREATE TABLE `logs` (`id` int NOT NULL, `line` text, PRIMARY KEY (`id`)) ENGINE=InnoDB;
INSERT INTO `logs` (`id`,`line`) VALUES (1,'a'),(2,'b'),(3,'c');
INSERT INTO `logs` (`id`,`line`) VALUES (4,'d');

--
-- View structure for view `v_names`
--

DROP VIEW IF EXISTS `v_names`;
CREATE ALGORITHM=UNDEFINED SQL SECURITY DEFINER VIEW `v_names` AS select `customers`.`name` AS `name` from `customers`;

--
-- Trigger `trg`
--

DROP TRIGGER IF EXISTS `trg`;
DELIMITER ;;
SET @saved_sql_mode = @@sql_mode ;;
SET sql_mode = 'NO_ENGINE_SUBSTITUTION' ;;
CREATE TRIGGER `trg` BEFORE INSERT ON `logs` FOR EACH ROW BEGIN SET NEW.line = 'x'; END ;;
SET sql_mode = @saved_sql_mode ;;
DELIMITER ;

-- Dump completed
"#;

const PG_DUMP: &str = r#"--
-- PostgreSQL database dump
--

\restrict k3y

SET statement_timeout = 0;
SET client_encoding = 'UTF8';
SELECT pg_catalog.set_config('search_path', '', false);

CREATE TYPE public.mood AS ENUM (
    'ok',
    'meh'
);

CREATE FUNCTION public.touch() RETURNS trigger
    LANGUAGE plpgsql
    AS $$ BEGIN NEW.note := 'a;b'; RETURN NEW; END $$;

CREATE TABLE public.items (
    id integer NOT NULL,
    tags text[],
    price numeric(40,20),
    ok boolean,
    payload bytea,
    meta jsonb,
    feeling public.mood,
    note text
);

CREATE TABLE sales.leads (
    id integer NOT NULL,
    email text
);

CREATE VIEW public.cheap AS
 SELECT id FROM public.items WHERE price < 1;

COPY public.items (id, tags, price, ok, payload, meta, feeling, note) FROM stdin;
1	{a,"b c",NULL}	12345678901234567890.12345678901234567890	t	\\x00ff	{"k": "v\\n"}	meh	tab\there\nnew \\ back
2	\N	\N	f	\\x	\N	\N	\N
\.

COPY sales.leads (id, email) FROM stdin;
7	l@x.es
\.

ALTER TABLE ONLY public.items
    ADD CONSTRAINT items_pkey PRIMARY KEY (id);

CREATE INDEX items_note_idx ON public.items USING btree (note);

CREATE TRIGGER items_touch BEFORE INSERT ON public.items FOR EACH ROW EXECUTE FUNCTION public.touch();

\unrestrict k3y
"#;

fn dir() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

async fn run(
    dump: &str,
    dialect: SqlDialect,
    opts: &ConvertOptions,
    target: &Path,
) -> Result<ConversionReport> {
    convert(
        dump.as_bytes(),
        dialect,
        target,
        opts,
        Arc::new(NoProgress),
        &CancellationToken::new(),
    )
    .await
}

fn rows(db: &Path, sql: &str) -> Vec<Vec<Value>> {
    let conn = rusqlite::Connection::open(db).unwrap();
    let mut stmt = conn.prepare(sql).unwrap();
    let n = stmt.column_count();
    stmt.query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect())
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

fn text(s: &str) -> Value {
    Value::Text(s.to_owned())
}

#[tokio::test]
async fn a_mysql_dump_converts_faithfully() {
    let tmp = dir();
    let db = tmp.path().join("x.sqlite");
    let report = run(
        MYSQL_DUMP,
        SqlDialect::MySql,
        &ConvertOptions::default(),
        &db,
    )
    .await
    .unwrap();
    assert_eq!(report.tables.len(), 2);
    let customers = &report.tables[0];
    assert_eq!(customers.rows, 3);
    assert_eq!(customers.primary_key, ["id"]);
    assert!(customers.create_sql.starts_with("CREATE TABLE `customers`"));
    let types: Vec<_> = customers
        .columns
        .iter()
        .map(|c| (c.sqlite_type.as_str(), c.kind))
        .collect();
    assert_eq!(types[0], ("", ColumnKind::Integer));
    assert_eq!(types[2], ("TEXT", ColumnKind::Decimal));
    assert_eq!(types[4], ("INTEGER", ColumnKind::Bit));
    assert_eq!(types[5], ("BLOB", ColumnKind::Binary));
    assert!(customers.warnings.iter().any(|w| w.contains("Fechas cero")));
    // Indexes are optional: not created by default.
    assert_eq!(customers.indexes.len(), 1);
    assert!(!customers.indexes[0].created);
    assert_eq!(
        report
            .objects
            .iter()
            .map(|o| (o.kind.as_str(), o.name.as_str()))
            .collect::<Vec<_>>(),
        [("view", "v_names"), ("trigger", "trg")]
    );
    assert!(report.objects[1].sql.contains("SET NEW.line = 'x'"));

    let got = rows(&db, "SELECT * FROM customers ORDER BY rowid");
    assert_eq!(
        got[0],
        vec![
            Value::Integer(1),
            text("Ana 'la' 🚀"),
            text("12345678901234567890.1234567890"),
            text("0000-00-00 00:00:00"),
            Value::Integer(0x155),
            Value::Blob(vec![0, 255, 16]),
            text("{\"a\": \"b\\n\"}"),
            text("b"),
        ]
    );
    assert_eq!(got[1][0], text("18446744073709551615"));
    assert_eq!(got[1][1], text("Luis;\n"));
    assert_eq!(got[1][5], Value::Blob(vec![]));
    assert_eq!(got[2][2], Value::Null);
    // The unsigned id sorts after every integer.
    let order = rows(&db, "SELECT id FROM customers ORDER BY id");
    assert_eq!(order.last().unwrap()[0], text("18446744073709551615"));
    assert_eq!(
        rows(&db, "SELECT count(*) FROM logs")[0][0],
        Value::Integer(4)
    );
}

#[tokio::test]
async fn samples_some_tables_and_indexes() {
    let tmp = dir();
    let db = tmp.path().join("x.sqlite");
    let report = run(
        MYSQL_DUMP,
        SqlDialect::MySql,
        &ConvertOptions {
            tables: Some(vec!["logs".into(), "customers".into()]),
            sample_rows: Some(2),
            create_indexes: true,
        },
        &db,
    )
    .await
    .unwrap();
    let logs = report.tables.iter().find(|t| t.name == "logs").unwrap();
    assert_eq!(logs.rows, 2);
    assert!(logs.sampled);
    let customers = report
        .tables
        .iter()
        .find(|t| t.name == "customers")
        .unwrap();
    assert!(customers.sampled);
    assert!(customers.indexes[0].created);
    let indexes = rows(
        &db,
        "SELECT name FROM sqlite_master WHERE type = 'index' AND sql IS NOT NULL",
    );
    assert_eq!(indexes, vec![vec![text("customers.idx_name")]]);

    let only = run(
        MYSQL_DUMP,
        SqlDialect::MySql,
        &ConvertOptions {
            tables: Some(vec!["logs".into()]),
            ..ConvertOptions::default()
        },
        &db,
    )
    .await
    .unwrap();
    assert_eq!(only.tables.len(), 1);
    assert_eq!(only.tables[0].rows, 4);
    assert!(!only.tables[0].sampled);
}

#[tokio::test]
async fn a_postgres_dump_with_copy() {
    let tmp = dir();
    let db = tmp.path().join("pg.sqlite");
    let report = run(
        PG_DUMP,
        SqlDialect::Postgres,
        &ConvertOptions {
            create_indexes: true,
            ..ConvertOptions::default()
        },
        &db,
    )
    .await
    .unwrap();
    let names: Vec<_> = report.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["items", "sales.leads"]);
    let items = &report.tables[0];
    assert_eq!(items.rows, 2);
    assert_eq!(items.primary_key, ["id"]);
    assert!(items.columns[0].primary_key);
    let kinds: Vec<_> = items.columns.iter().map(|c| c.kind).collect();
    assert_eq!(
        kinds,
        [
            ColumnKind::Integer,
            ColumnKind::Array,
            ColumnKind::Decimal,
            ColumnKind::Boolean,
            ColumnKind::Binary,
            ColumnKind::Json,
            ColumnKind::Enum,
            ColumnKind::Text
        ]
    );
    assert!(
        items.indexes.iter().all(|i| i.created),
        "{:?}",
        items.indexes
    );
    let got = rows(&db, "SELECT * FROM items ORDER BY id");
    assert_eq!(
        got[0],
        vec![
            Value::Integer(1),
            text("{a,\"b c\",NULL}"),
            text("12345678901234567890.12345678901234567890"),
            Value::Integer(1),
            Value::Blob(vec![0, 255]),
            text("{\"k\": \"v\\n\"}"),
            text("meh"),
            text("tab\there\nnew \\ back"),
        ]
    );
    assert_eq!(
        got[1],
        vec![
            Value::Integer(2),
            Value::Null,
            Value::Null,
            Value::Integer(0),
            Value::Blob(vec![]),
            Value::Null,
            Value::Null,
            Value::Null
        ]
    );
    assert_eq!(
        rows(&db, "SELECT * FROM \"sales.leads\""),
        vec![vec![Value::Integer(7), text("l@x.es")]]
    );
    let kinds: Vec<_> = report
        .objects
        .iter()
        .map(|o| (o.kind.as_str(), o.name.as_str()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("type", "mood"),
            ("function", "touch"),
            ("view", "cheap"),
            ("trigger", "items_touch")
        ]
    );
    // The primary key is a unique index.
    let dup = rusqlite::Connection::open(&db)
        .unwrap()
        .execute("INSERT INTO items (id) VALUES (1)", []);
    assert!(dup.is_err());
}

#[tokio::test]
async fn the_progress_names_the_table_and_counts_rows() {
    let tmp = dir();
    let db = tmp.path().join("x.sqlite");
    let seen: Arc<Mutex<Vec<Progress>>> = Arc::default();
    let sink = seen.clone();
    let progress: Arc<dyn ProgressSink> = Arc::new(move |p: Progress| sink.lock().unwrap().push(p));
    convert(
        MYSQL_DUMP.as_bytes(),
        SqlDialect::MySql,
        &db,
        &ConvertOptions::default(),
        progress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let seen = seen.lock().unwrap();
    let tables: Vec<_> = seen.iter().filter_map(|p| p.current_item.clone()).collect();
    assert!(tables.contains(&"customers".to_owned()));
    assert!(tables.contains(&"logs".to_owned()));
    let last = seen.last().unwrap();
    assert_eq!(last.bytes_done, MYSQL_DUMP.len() as u64);
}

#[tokio::test]
async fn cancellation_and_errors_leave_nothing() {
    let tmp = dir();
    let db = tmp.path().join("x.sqlite");
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = convert(
        MYSQL_DUMP.as_bytes(),
        SqlDialect::MySql,
        &db,
        &ConvertOptions::default(),
        Arc::new(NoProgress),
        &cancel,
    )
    .await
    .unwrap_err();
    assert!(err.is_cancelled());
    assert!(!db.exists());

    // A big dump cancelled while it converts.
    let mut big = String::from("CREATE TABLE `t` (`id` int, `v` text);\n");
    for chunk in 0..200 {
        big.push_str("INSERT INTO `t` VALUES ");
        let rows: Vec<String> = (0..1000)
            .map(|i| format!("({},'row {i}')", chunk * 1000 + i))
            .collect();
        big.push_str(&rows.join(","));
        big.push_str(";\n");
    }
    let cancel = CancellationToken::new();
    let trip = cancel.clone();
    let progress: Arc<dyn ProgressSink> = Arc::new(move |p: Progress| {
        if p.items_done > 10_000 {
            trip.cancel();
        }
    });
    let err = convert(
        big.as_bytes(),
        SqlDialect::MySql,
        &db,
        &ConvertOptions::default(),
        progress,
        &cancel,
    )
    .await
    .unwrap_err();
    assert!(err.is_cancelled());
    assert!(!db.exists());

    // A read error.
    struct Broken;
    impl AsyncRead for Broken {
        fn poll_read(
            self: std::pin::Pin<&mut Self>,
            _: &mut std::task::Context<'_>,
            _: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            std::task::Poll::Ready(Err(std::io::Error::other("boom")))
        }
    }
    let err = convert(
        Broken,
        SqlDialect::MySql,
        &db,
        &ConvertOptions::default(),
        Arc::new(NoProgress),
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(!err.is_cancelled());
    assert!(!db.exists());
}
