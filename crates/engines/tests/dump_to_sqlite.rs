//! The data explorer's conversion (SDD §14.13) against real dumps, in Docker:
//!
//! - **MySQL 8.4 and MariaDB 11**: the hard data of the round trip (BLOB with every byte
//!   0x00–0xFF, NULL, zero dates, `DECIMAL(30,10)`, JSON with escapes, utf8mb4 emojis, BIT,
//!   ENUM/SET, `BIGINT UNSIGNED` maximum, quotes and backslashes) → the native dump → SQLite,
//!   compared **value by value** with the source.
//! - **PostgreSQL 16** with `pg_dump` (plain, `COPY … FROM stdin`): NULL `\N`, escaped tabs and
//!   newlines, arrays, JSON/JSONB, `bytea`, enums, big numerics, a schema other than `public`.
//!
//! Requires Docker (and `pg_dump`, `brew install libpq`):
//! `cargo test -p arka-engines --test dump_to_sqlite -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_engines::dump_to_sqlite::{self, ColumnKind, ConvertOptions, SqlDialect};
use arka_engines::mysql_dump::{self, DumpOptions, MySqlConnInfo, TlsMode};
use arka_engines::postgres::{self, PgConnInfo, PgDumpOptions, PgTls};
use arka_engines::{CancellationToken, NoProgress};
use mysql_async::prelude::Queryable;
use mysql_async::{Row, Value as MyValue};
use rusqlite::types::Value;
use secrecy::SecretString;
use sqlx::{Connection, PgConnection, Row as _};
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const ROOT_PW: &str = "rootpw-Arka1";
const JSON_LIT: &str =
    r#"'{"a": "it''s \\"q\\"", "n": [1, 2.5, null], "u": "\\u00e9", "e": "🎉"}'"#;

#[derive(Clone, Copy, Debug)]
enum Flavor {
    MySql84,
    MariaDb11,
}

async fn start_mysql(flavor: Flavor) -> (ContainerAsync<GenericImage>, MySqlConnInfo) {
    let (image, tag, env) = match flavor {
        Flavor::MySql84 => ("mysql", "8.4", "MYSQL_ROOT_PASSWORD"),
        Flavor::MariaDb11 => ("mariadb", "11", "MARIADB_ROOT_PASSWORD"),
    };
    let container = GenericImage::new(image, tag)
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var(env, ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start container");
    let port = container.get_host_port_ipv4(3306).await.unwrap();
    let mut info = MySqlConnInfo::new("127.0.0.1", port, "root", SecretString::from(ROOT_PW));
    info.tls = TlsMode::Preferred;
    let deadline = Instant::now() + Duration::from_secs(180);
    while mysql_dump::probe(&info).await.is_err() {
        assert!(Instant::now() < deadline, "{flavor:?} never became ready");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    (container, info)
}

async fn conn(info: &MySqlConnInfo, db: Option<&str>) -> mysql_async::Conn {
    let opts = mysql_async::OptsBuilder::default()
        .ip_or_hostname(info.host.clone())
        .tcp_port(info.port)
        .user(Some("root"))
        .pass(Some(ROOT_PW))
        .db_name(db)
        .prefer_socket(false);
    mysql_async::Conn::new(opts).await.unwrap()
}

async fn mysql_schema(info: &MySqlConnInfo, flavor: Flavor) {
    let mut c = conn(info, None).await;
    let all_bytes: String = (0u8..=255).map(|b| format!("{b:02X}")).collect();
    let stmts = vec![
        "SET SESSION sql_mode = ''".to_owned(),
        "SET SESSION time_zone = '+00:00'".to_owned(),
        "CREATE DATABASE src CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci".to_owned(),
        "USE src".to_owned(),
        "CREATE TABLE hard (
            id INT AUTO_INCREMENT PRIMARY KEY,
            b BLOB, vb VARBINARY(16), bin4 BINARY(4),
            n_int INT NULL, n_text TEXT NULL,
            dt DATETIME(6), d DATE, ts TIMESTAMP NULL DEFAULT NULL, t TIME,
            zero_dt DATETIME DEFAULT '0000-00-00 00:00:00', zero_d DATE,
            dec1 DECIMAL(30,10), f FLOAT, dbl DOUBLE,
            j JSON NULL,
            emoji VARCHAR(100) CHARACTER SET utf8mb4,
            latin VARCHAR(50) CHARACTER SET latin1,
            bits BIT(10), flag BIT(1), wide BIT(64),
            e ENUM('a','b','c'), s SET('x','y'),
            yr YEAR, big BIGINT UNSIGNED, small TINYINT, neg BIGINT,
            gen INT AS (n_int * 2) VIRTUAL,
            KEY (n_int)
        ) ENGINE=InnoDB"
            .to_owned(),
        "CREATE TABLE `we``ird name` (`col ``x`` y` INT) ENGINE=InnoDB".to_owned(),
        "CREATE TABLE bulk (id INT PRIMARY KEY, payload VARCHAR(200), blobby VARBINARY(64)) ENGINE=InnoDB".to_owned(),
        format!(
            "INSERT INTO hard (b, vb, bin4, n_int, n_text, dt, d, ts, t, zero_dt, zero_d, dec1, f, dbl, j,
                emoji, latin, bits, flag, wide, e, s, yr, big, small, neg) VALUES
             (UNHEX('{all_bytes}'), 0x00FF00FF, 0x00000000, NULL, NULL,
              '2026-11-26 03:15:00.123456', '2024-02-29', '2026-01-01 00:00:01', '-838:59:59',
              '0000-00-00 00:00:00', '0000-00-00', '-12345678901234567890.0123456789', 3.14159, 2.718281828459045,
              {JSON_LIT},
              '🎉👩‍💻 café ñ 漢字', 'ñandú', b'1010101010', b'1', b'1111111111111111111111111111111111111111111111111111111111111111',
              'b', 'x,y', 2026, 18446744073709551615, -128, -9223372036854775808)"
        ),
        "INSERT INTO hard (id) VALUES (100)".to_owned(),
        "INSERT INTO hard (n_int, n_text, emoji, b, dec1, zero_dt, bits, flag) VALUES
            (7, 'back\\\\slash \\'q\\' \"dq\" \\n nl \\r cr \\t tab \\0 nul \\Z ctrlz %_', '', '', 0.0000000001,
             '2026-00-00 00:00:00', b'0', b'0')"
            .to_owned(),
        "INSERT INTO `we``ird name` VALUES (1), (NULL)".to_owned(),
        "CREATE VIEW v_summary AS SELECT id, emoji FROM hard WHERE n_int IS NOT NULL".to_owned(),
        "CREATE TRIGGER trg_hard_bi BEFORE INSERT ON hard FOR EACH ROW SET NEW.n_int = IFNULL(NEW.n_int, 0) + 1000".to_owned(),
        "CREATE PROCEDURE p_count(OUT n INT) BEGIN SELECT COUNT(*) INTO n FROM hard; END".to_owned(),
        "CREATE FUNCTION f_double(x INT) RETURNS INT DETERMINISTIC NO SQL RETURN x * 2".to_owned(),
    ];
    for s in stmts {
        c.query_drop(&s)
            .await
            .unwrap_or_else(|e| panic!("{flavor:?}: {e}\n{s}"));
    }
    for chunk in 0..3 {
        let values: Vec<String> = (0..1000)
            .map(|i| {
                let id = chunk * 1000 + i;
                format!("({id}, REPEAT('x{id}', 10), UNHEX(SHA2('{id}', 256)))")
            })
            .collect();
        c.query_drop(format!("INSERT INTO bulk VALUES {}", values.join(",")))
            .await
            .unwrap();
    }
    c.disconnect().await.unwrap();
}

async fn convert(
    dump: Vec<u8>,
    dialect: SqlDialect,
    target: &Path,
    opts: &ConvertOptions,
) -> dump_to_sqlite::ConversionReport {
    dump_to_sqlite::convert(
        dump.as_slice(),
        dialect,
        target,
        opts,
        Arc::new(NoProgress),
        &CancellationToken::new(),
    )
    .await
    .unwrap()
}

fn sqlite_rows(db: &Path, table: &str, order: &str) -> (Vec<String>, Vec<Vec<Value>>) {
    let c = rusqlite::Connection::open(db).unwrap();
    let mut stmt = c
        .prepare(&format!(
            "SELECT * FROM {} ORDER BY {order}",
            dump_to_sqlite::quote(table)
        ))
        .unwrap();
    let names: Vec<String> = stmt.column_names().map(str::to_owned).collect();
    let n = names.len();
    let rows = stmt
        .query_map([], |r| (0..n).map(|i| r.get::<_, Value>(i)).collect())
        .unwrap()
        .map(Result::unwrap)
        .collect();
    (names, rows)
}

/// One value of the source (text protocol) against SQLite.
fn same(source: Option<&[u8]>, kind: ColumnKind, target: &Value) -> bool {
    match (source, target) {
        (None, Value::Null) => true,
        (Some(b), Value::Blob(t)) => b == t.as_slice(),
        (Some(b), Value::Text(t)) => b == t.as_bytes(),
        (Some(b), Value::Integer(i)) => std::str::from_utf8(b).unwrap() == i.to_string(),
        (Some(b), Value::Real(r)) if kind == ColumnKind::Real => {
            std::str::from_utf8(b).unwrap().parse::<f64>().unwrap() == *r
        }
        _ => false,
    }
}

fn mysql_cell(row: &Row, i: usize) -> Option<Vec<u8>> {
    match row.as_ref(i) {
        None | Some(MyValue::NULL) => None,
        Some(MyValue::Bytes(b)) => Some(b.clone()),
        Some(other) => panic!("text protocol: {other:?}"),
    }
}

async fn mysql_fidelity(flavor: Flavor) {
    let (_container, info) = start_mysql(flavor).await;
    mysql_schema(&info, flavor).await;
    let mut dump: Vec<u8> = Vec::new();
    mysql_dump::dump(
        &info,
        "src",
        &DumpOptions {
            batch_bytes: 8 * 1024,
            ..DumpOptions::default()
        },
        &mut dump,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("x.sqlite");
    let report = convert(
        dump.clone(),
        SqlDialect::MySql,
        &db,
        &ConvertOptions {
            create_indexes: true,
            ..ConvertOptions::default()
        },
    )
    .await;
    assert!(
        report.warnings.is_empty(),
        "{flavor:?}: {:?}",
        report.warnings
    );
    let names: Vec<_> = report.tables.iter().map(|t| t.name.as_str()).collect();
    for t in ["hard", "we`ird name", "bulk"] {
        assert!(names.contains(&t), "{flavor:?}: {names:?}");
    }
    let objects: Vec<_> = report
        .objects
        .iter()
        .map(|o| (o.kind.as_str(), o.name.as_str()))
        .collect();
    for o in [
        ("view", "v_summary"),
        ("trigger", "trg_hard_bi"),
        ("procedure", "p_count"),
        ("function", "f_double"),
    ] {
        assert!(objects.contains(&o), "{flavor:?}: {objects:?}");
    }

    let mut c = conn(&info, Some("src")).await;
    c.query_drop("SET SESSION time_zone = '+00:00'")
        .await
        .unwrap();
    for (table, order) in [
        ("hard", "id"),
        ("we`ird name", "`col ``x`` y`"),
        ("bulk", "id"),
    ] {
        let report = report.tables.iter().find(|t| t.name == table).unwrap();
        let (columns, target) = sqlite_rows(
            &db,
            table,
            &dump_to_sqlite::quote(order.replace("``", "`").trim_matches('`')),
        );
        // Generated columns have no values in the dump.
        assert!(!columns.contains(&"gen".to_owned()));
        let exprs: Vec<String> = columns
            .iter()
            .map(|c| {
                let kind = report.columns.iter().find(|r| &r.name == c).unwrap().kind;
                let ident = format!("`{}`", c.replace('`', "``"));
                match kind {
                    ColumnKind::Bit => format!("CAST({ident} + 0 AS CHAR)"),
                    ColumnKind::Real => format!("{ident} + 0e0"),
                    _ => ident,
                }
            })
            .collect();
        let rows: Vec<Row> = c
            .query(format!(
                "SELECT {} FROM `{}` ORDER BY {order}",
                exprs.join(", "),
                table.replace('`', "``")
            ))
            .await
            .unwrap();
        assert_eq!(rows.len(), target.len(), "{flavor:?} {table}");
        assert_eq!(report.rows as usize, rows.len());
        for (r, (source, converted)) in rows.iter().zip(&target).enumerate() {
            for (i, name) in columns.iter().enumerate() {
                let kind = report
                    .columns
                    .iter()
                    .find(|c| &c.name == name)
                    .unwrap()
                    .kind;
                let s = mysql_cell(source, i);
                assert!(
                    same(s.as_deref(), kind, &converted[i]),
                    "{flavor:?} {table}[{r}].{name} ({kind:?}): source {:?} ≠ sqlite {:?}",
                    s.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()),
                    converted[i]
                );
            }
        }
    }
    // The difficult values, explicitly.
    let (_, hard) = sqlite_rows(&db, "hard", "id");
    let col = |name: &str| {
        let (names, _) = sqlite_rows(&db, "hard", "id");
        names.iter().position(|n| n == name).unwrap()
    };
    assert_eq!(hard[0][col("b")], Value::Blob((0u8..=255).collect()));
    assert_eq!(
        hard[0][col("big")],
        Value::Text("18446744073709551615".into())
    );
    assert_eq!(
        hard[0][col("wide")],
        Value::Text("18446744073709551615".into())
    );
    assert_eq!(hard[0][col("neg")], Value::Integer(i64::MIN));
    assert_eq!(
        hard[0][col("dec1")],
        Value::Text("-12345678901234567890.0123456789".into())
    );
    assert_eq!(
        hard[0][col("zero_dt")],
        Value::Text("0000-00-00 00:00:00".into())
    );
    assert_eq!(hard[0][col("bits")], Value::Integer(0b10_1010_1010));
    assert_eq!(
        hard[0][col("emoji")],
        Value::Text("🎉👩‍💻 café ñ 漢字".into())
    );
    assert_eq!(hard[1][col("n_text")], Value::Null);
    assert_eq!(
        hard[1][col("n_text")],
        Value::Null,
        "the row with only an id"
    );
    let hard_report = report.tables.iter().find(|t| t.name == "hard").unwrap();
    assert_eq!(hard_report.primary_key, ["id"]);
    assert!(hard_report.warnings.iter().any(|w| w.contains("gen")));
    assert!(
        hard_report
            .indexes
            .iter()
            .any(|i| i.created && i.columns == ["n_int"])
    );

    // A sample of some tables.
    let sample = tmp.path().join("s.sqlite");
    let report = convert(
        dump,
        SqlDialect::MySql,
        &sample,
        &ConvertOptions {
            tables: Some(vec!["bulk".into()]),
            sample_rows: Some(250),
            create_indexes: false,
        },
    )
    .await;
    assert_eq!(report.tables.len(), 1);
    assert_eq!(report.tables[0].rows, 250);
    assert!(report.tables[0].sampled);
    let (_, rows) = sqlite_rows(&sample, "bulk", "id");
    assert_eq!(rows.len(), 250);
    assert_eq!(rows[249][0], Value::Integer(249));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Docker"]
async fn mysql_and_mariadb_dumps_convert_value_by_value() {
    tokio::join!(
        mysql_fidelity(Flavor::MySql84),
        mysql_fidelity(Flavor::MariaDb11)
    );
}

// --- PostgreSQL ------------------------------------------------------------------------------

const PG_PASSWORD: &str = "pg-Arka1";

const PG_SEED: &str = r#"
CREATE TYPE mood AS ENUM ('ok', 'meh');
CREATE SCHEMA sales;
CREATE TABLE items (
    id integer PRIMARY KEY,
    tags text[],
    nums integer[],
    price numeric(40,20),
    ok boolean,
    payload bytea,
    meta jsonb,
    raw json,
    feeling mood,
    note text,
    seen timestamptz,
    big bigint,
    ratio double precision
);
CREATE INDEX items_note_idx ON items (note);
CREATE TABLE sales.leads (id int PRIMARY KEY, email text);
CREATE VIEW cheap AS SELECT id FROM items WHERE price < 1;
CREATE FUNCTION touch() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN NEW.note := 'a;b'; RETURN NEW; END $$;
INSERT INTO items VALUES
 (1, ARRAY['a', 'b c', NULL, 'q"x', 'back\slash'], ARRAY[1,2,3], 12345678901234567890.12345678901234567890, true,
  decode('00ff10', 'hex'), '{"k": "v\n", "e": "🎉"}', '{"raw": [1, 2.50]}', 'meh',
  E'tab\there\nnew \\ back ''quote''', '2026-11-26 03:15:00.123+00', 9223372036854775807, 0.1),
 (2, NULL, '{}', NULL, false, '\x', NULL, NULL, NULL, NULL, NULL, -9223372036854775808, 'NaN'),
 (3, '{}', NULL, -0.00000000000000000001, NULL, NULL, '[]', 'null', 'ok', '', NULL, 0, '-Infinity');
UPDATE items SET payload = (SELECT decode(string_agg(lpad(to_hex(g), 2, '0'), '' ORDER BY g), 'hex') FROM generate_series(0, 255) g) WHERE id = 3;
INSERT INTO sales.leads SELECT g, 'l' || g || '@x.es' FROM generate_series(1, 20) g;
CREATE TRIGGER items_touch BEFORE INSERT ON items FOR EACH ROW EXECUTE FUNCTION touch();
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Docker (postgres:16) and pg_dump"]
async fn a_pg_dump_with_copy_converts_value_by_value() {
    let container = GenericImage::new("postgres", "16")
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::message_on_stderr(
            "database system is ready to accept connections",
        ))
        .with_env_var("POSTGRES_PASSWORD", PG_PASSWORD)
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start postgres:16");
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    let url =
        format!("postgres://postgres:{PG_PASSWORD}@127.0.0.1:{port}/postgres?sslmode=disable");
    let mut c = loop {
        if let Ok(c) = PgConnection::connect(&url).await {
            break c;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    sqlx::raw_sql(PG_SEED).execute(&mut c).await.unwrap();

    let mut info = PgConnInfo::new(
        "127.0.0.1",
        port,
        "postgres",
        SecretString::from(PG_PASSWORD),
    );
    info.tls = PgTls::Prefer;
    let mut dump: Vec<u8> = Vec::new();
    postgres::dump(
        &info,
        "postgres",
        &PgDumpOptions::default(),
        &mut dump,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert!(String::from_utf8_lossy(&dump).contains("COPY public.items"));

    let tmp = tempfile::tempdir().unwrap();
    let db = tmp.path().join("pg.sqlite");
    let report = convert(
        dump,
        SqlDialect::Postgres,
        &db,
        &ConvertOptions {
            create_indexes: true,
            ..ConvertOptions::default()
        },
    )
    .await;
    let names: Vec<_> = report.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["items", "sales.leads"]);
    let items = &report.tables[0];
    assert_eq!(items.primary_key, ["id"]);
    assert!(
        items.indexes.iter().all(|i| i.created),
        "{:?}",
        items.indexes
    );
    let kind = |n: &str| items.columns.iter().find(|c| c.name == n).unwrap().kind;
    assert_eq!(kind("tags"), ColumnKind::Array);
    assert_eq!(kind("feeling"), ColumnKind::Enum);
    assert_eq!(kind("price"), ColumnKind::Decimal);
    let objects: Vec<_> = report
        .objects
        .iter()
        .map(|o| (o.kind.as_str(), o.name.as_str()))
        .collect();
    for o in [
        ("type", "mood"),
        ("view", "cheap"),
        ("function", "touch"),
        ("trigger", "items_touch"),
    ] {
        assert!(objects.contains(&o), "{objects:?}");
    }

    // Value by value: the text of each value in PostgreSQL (`::text`, bytea as bytes).
    let (columns, target) = sqlite_rows(&db, "items", "id");
    let exprs: Vec<String> = columns
        .iter()
        .map(|c| match kind(c) {
            ColumnKind::Binary => format!("\"{c}\""),
            ColumnKind::Boolean => {
                format!("CASE WHEN \"{c}\" THEN '1' WHEN NOT \"{c}\" THEN '0' END")
            }
            _ => format!("\"{c}\"::text"),
        })
        .collect();
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {} FROM items ORDER BY id",
        exprs.join(", ")
    )))
    .fetch_all(&mut c)
    .await
    .unwrap();
    assert_eq!(rows.len(), target.len());
    for (r, (source, converted)) in rows.iter().zip(&target).enumerate() {
        for (i, name) in columns.iter().enumerate() {
            let k = kind(name);
            let s: Option<Vec<u8>> = if k == ColumnKind::Binary {
                source.get::<Option<Vec<u8>>, _>(i)
            } else {
                source.get::<Option<String>, _>(i).map(String::into_bytes)
            };
            let ok = match (&s, &converted[i]) {
                // PostgreSQL prints floats with its own shortest form.
                (Some(b), Value::Real(f)) => {
                    std::str::from_utf8(b).unwrap().parse::<f64>().unwrap() == *f
                }
                _ => same(s.as_deref(), k, &converted[i]),
            };
            assert!(
                ok,
                "items[{r}].{name} ({k:?}): source {:?} ≠ sqlite {:?}",
                s.as_ref().map(|b| String::from_utf8_lossy(b).into_owned()),
                converted[i]
            );
        }
    }
    assert_eq!(
        target[0][columns.iter().position(|c| c == "note").unwrap()],
        Value::Text("tab\there\nnew \\ back 'quote'".into())
    );
    assert_eq!(
        target[1][columns.iter().position(|c| c == "tags").unwrap()],
        Value::Null
    );
    assert_eq!(
        target[2][columns.iter().position(|c| c == "payload").unwrap()],
        Value::Blob((0u8..=255).collect())
    );
    let (_, leads) = sqlite_rows(&db, "sales.leads", "id");
    assert_eq!(leads.len(), 20);
    let _ = c.close().await;
}
