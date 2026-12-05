//! PostgreSQL 16 in Docker: inspection, `pg_dump` → `psql` round trip with identical
//! checksums per table, `ReplaceExisting`, `Only(tables)`, errors (credentials, missing
//! database) and cancellation.
//!
//! Requires Docker and the PostgreSQL client tools on this computer (`brew install libpq`):
//! `cargo test -p arka-engines --test postgres -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use arka_engines::postgres::{
    self, PgConnInfo, PgDumpOptions, PgRelKind, PgRestoreMode, PgRestoreOptions, PgTls,
};
use arka_engines::{CancellationToken, EngineError, NoProgress};
use secrecy::SecretString;
use sqlx::{Connection, PgConnection, Row};
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const PASSWORD: &str = "pg-Arka1";

pub async fn start_postgres() -> (ContainerAsync<GenericImage>, u16) {
    let container = GenericImage::new("postgres", "16")
        .with_exposed_port(5432.tcp())
        .with_wait_for(WaitFor::message_on_stderr(
            "database system is ready to accept connections",
        ))
        .with_env_var("POSTGRES_PASSWORD", PASSWORD)
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start postgres:16");
    let port = container.get_host_port_ipv4(5432).await.unwrap();
    // The image restarts once after initdb: wait until it really answers.
    for _ in 0..100 {
        if PgConnection::connect(&url(port, "postgres")).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    (container, port)
}

fn url(port: u16, db: &str) -> String {
    format!("postgres://postgres:{PASSWORD}@127.0.0.1:{port}/{db}?sslmode=disable")
}

fn info(port: u16) -> PgConnInfo {
    let mut info = PgConnInfo::new("127.0.0.1", port, "postgres", SecretString::from(PASSWORD));
    info.tls = PgTls::Prefer;
    info
}

async fn exec(port: u16, db: &str, sql: &str) {
    let mut c = PgConnection::connect(&url(port, db)).await.unwrap();
    sqlx::raw_sql(sqlx::AssertSqlSafe(sql))
        .execute(&mut c)
        .await
        .unwrap();
}

const SEED: &str = r"
CREATE TYPE mood AS ENUM ('ok', 'meh');
CREATE TABLE customers (id serial PRIMARY KEY, name text NOT NULL, feeling mood DEFAULT 'ok');
CREATE TABLE orders (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    customer_id int REFERENCES customers(id),
    total numeric(12,2),
    note text,
    payload bytea,
    created_at timestamptz DEFAULT now()
);
CREATE INDEX orders_customer_idx ON orders (customer_id);
CREATE TABLE invoices (id serial PRIMARY KEY, order_id bigint REFERENCES orders(id));
CREATE VIEW order_totals AS SELECT customer_id, sum(total) AS total FROM orders GROUP BY customer_id;
CREATE SCHEMA sales;
CREATE TABLE sales.leads (id int PRIMARY KEY, email text);
CREATE TABLE logs (id serial PRIMARY KEY, line text);
INSERT INTO customers (name, feeling) SELECT 'cliente ñ ' || g, 'meh' FROM generate_series(1, 50) g;
INSERT INTO orders (customer_id, total, note, payload)
  SELECT (g % 50) + 1, g * 1.25, E'línea\ttab\nnueva \\ barra', decode(md5(g::text), 'hex')
  FROM generate_series(1, 2000) g;
INSERT INTO invoices (order_id) SELECT g FROM generate_series(1, 300) g;
INSERT INTO sales.leads SELECT g, 'l' || g || '@x.es' FROM generate_series(1, 20) g;
INSERT INTO logs (line) SELECT 'log ' || g FROM generate_series(1, 100) g;
";

const TABLES: [&str; 5] = ["customers", "orders", "invoices", "sales.leads", "logs"];

async fn checksums(port: u16, db: &str) -> Vec<(String, i64, String)> {
    let mut c = PgConnection::connect(&url(port, db)).await.unwrap();
    let mut out = Vec::new();
    for t in TABLES {
        let (schema, table) = postgres::split_table(t);
        let row = sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT count(*), coalesce(md5(string_agg(x::text, '|' ORDER BY x::text)), '') \
             FROM \"{schema}\".\"{table}\" x"
        )))
        .fetch_one(&mut c)
        .await
        .unwrap();
        out.push((t.to_owned(), row.get::<i64, _>(0), row.get::<String, _>(1)));
    }
    out
}

async fn dump_to_vec(
    port: u16,
    db: &str,
    opts: &PgDumpOptions,
) -> (Vec<u8>, postgres::PgDumpStats) {
    let mut out: Vec<u8> = Vec::new();
    let stats = postgres::dump(
        &info(port),
        db,
        opts,
        &mut out,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    (out, stats)
}

async fn restore(
    port: u16,
    db: &str,
    mode: PgRestoreMode,
    tables: Option<Vec<&str>>,
    sql: &[u8],
) -> Result<postgres::PgRestoreStats, EngineError> {
    postgres::restore(
        &info(port),
        db,
        &PgRestoreOptions {
            mode,
            tables: tables.map(|t| t.into_iter().map(str::to_owned).collect()),
        },
        sql,
        &NoProgress,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Docker (postgres:16) and pg_dump/psql"]
async fn postgres_round_trip_replace_and_some_tables() {
    let (_pg, port) = start_postgres().await;
    exec(port, "postgres", "CREATE DATABASE shop").await;
    exec(port, "shop", SEED).await;

    // Inspection.
    let probe = postgres::probe(&info(port)).await.unwrap();
    assert!(probe.server_version.starts_with("16."), "{probe:?}");
    let dbs = postgres::list_databases(&info(port)).await.unwrap();
    assert!(
        dbs.iter()
            .any(|d| d.name == "shop" && d.size_bytes.unwrap_or(0) > 0)
    );
    let catalog = postgres::inspect(&info(port), "shop").await.unwrap();
    let names: Vec<_> = catalog.tables.iter().map(|t| t.name.as_str()).collect();
    for t in TABLES {
        assert!(names.contains(&t), "{names:?}");
    }
    assert!(
        catalog
            .tables
            .iter()
            .any(|t| t.name == "order_totals" && t.kind == PgRelKind::View)
    );
    assert!(postgres::estimate(&info(port), "shop", None).await.unwrap() > 0);

    // Full dump → a new database: same rows and checksums.
    let (sql, stats) = dump_to_vec(port, "shop", &PgDumpOptions::default()).await;
    assert_eq!(stats.total_bytes, sql.len() as u64);
    let orders = stats.per_table.iter().find(|t| t.name == "orders").unwrap();
    assert_eq!(orders.rows, 2000);
    assert!(
        stats
            .per_table
            .iter()
            .any(|t| t.name == "sales.leads" && t.rows == 20)
    );
    let text = String::from_utf8_lossy(&sql);
    assert!(!text.contains(PASSWORD));
    assert!(!text.contains("OWNER TO"), "dumps are portable");
    let original = checksums(port, "shop").await;
    let r = restore(port, "shop_copy", PgRestoreMode::CreateNew, None, &sql)
        .await
        .unwrap();
    assert!(
        r.tables.contains(&"orders".to_owned()) && r.statements > 10,
        "{r:?}"
    );
    assert_eq!(checksums(port, "shop_copy").await, original);
    assert!(
        postgres::database_exists(&info(port), "shop_copy")
            .await
            .unwrap()
    );
    let counts = postgres::count_rows(
        &info(port),
        "shop_copy",
        &["orders".into(), "order_totals".into()],
    )
    .await
    .unwrap();
    assert_eq!(counts, vec![("orders".to_owned(), 2000)]);

    // CreateNew over an existing database is refused; ReplaceExisting needs one.
    let err = restore(port, "shop_copy", PgRestoreMode::CreateNew, None, &sql)
        .await
        .unwrap_err();
    assert!(matches!(err, EngineError::InvalidInput(_)), "{err:?}");
    let err = restore(port, "nope", PgRestoreMode::ReplaceExisting, None, &sql)
        .await
        .unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");

    // ReplaceExisting brings the data back after changes.
    exec(
        port,
        "shop_copy",
        "DELETE FROM invoices; UPDATE orders SET total = 0; DELETE FROM logs WHERE id > 10;",
    )
    .await;
    assert_ne!(checksums(port, "shop_copy").await, original);
    restore(
        port,
        "shop_copy",
        PgRestoreMode::ReplaceExisting,
        None,
        &sql,
    )
    .await
    .unwrap();
    assert_eq!(checksums(port, "shop_copy").await, original);

    // Only(orders): orders comes back, the others keep their changes, the view and the
    // foreign key of invoices survive.
    exec(
        port,
        "shop_copy",
        "UPDATE orders SET total = 0; DELETE FROM logs WHERE id > 10;",
    )
    .await;
    let r = restore(
        port,
        "shop_copy",
        PgRestoreMode::ReplaceExisting,
        Some(vec!["orders"]),
        &sql,
    )
    .await
    .unwrap();
    assert_eq!(r.tables, vec!["orders".to_owned()]);
    let now = checksums(port, "shop_copy").await;
    assert_eq!(now[1], original[1], "orders restored");
    assert_eq!(now[4].1, 10, "logs untouched");
    let mut c = PgConnection::connect(&url(port, "shop_copy"))
        .await
        .unwrap();
    let fk: i64 =
        sqlx::query("SELECT count(*) FROM pg_constraint WHERE conname = 'invoices_order_id_fkey'")
            .fetch_one(&mut c)
            .await
            .unwrap()
            .get(0);
    assert_eq!(fk, 1, "the foreign key of invoices was rebuilt");
    let view: i64 = sqlx::query("SELECT count(*) FROM order_totals")
        .fetch_one(&mut c)
        .await
        .unwrap()
        .get(0);
    assert_eq!(view, 50);
    // The identity keeps counting after the restore.
    sqlx::query("INSERT INTO orders (customer_id, total) VALUES (1, 1)")
        .execute(&mut c)
        .await
        .unwrap();

    // A dump of some tables (`pg_dump -t`, logs without rows) into a new database.
    let (some, stats) = dump_to_vec(
        port,
        "shop",
        &PgDumpOptions {
            tables: Some(vec!["logs".into(), "sales.leads".into(), "invoices".into()]),
            exclude_data: vec!["logs".into()],
        },
    )
    .await;
    assert!(
        stats
            .per_table
            .iter()
            .any(|t| t.name == "logs" && t.rows == 0)
    );
    restore(
        port,
        "shop_some",
        PgRestoreMode::CreateNew,
        Some(vec!["logs", "sales.leads"]),
        &some,
    )
    .await
    .unwrap();
    let mut c = PgConnection::connect(&url(port, "shop_some"))
        .await
        .unwrap();
    let n: i64 = sqlx::query("SELECT count(*) FROM sales.leads")
        .fetch_one(&mut c)
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 20);
    let tables: i64 =
        sqlx::query("SELECT count(*) FROM pg_tables WHERE tablename IN ('logs', 'invoices')")
            .fetch_one(&mut c)
            .await
            .unwrap()
            .get(0);
    assert_eq!(tables, 1, "logs (empty) yes, invoices no");
    // `pg_dump -t` leaves out the types a table uses: a clear error, nothing half done.
    let (customers, _) = dump_to_vec(
        port,
        "shop",
        &PgDumpOptions {
            tables: Some(vec!["customers".into()]),
            exclude_data: vec![],
        },
    )
    .await;
    let err = restore(
        port,
        "shop_types",
        PgRestoreMode::CreateNew,
        None,
        &customers,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("mood"), "{err:?}");
    postgres::drop_database(&info(port), "shop_types")
        .await
        .unwrap();

    // A failing restore leaves the target as it was (single transaction).
    let broken = [sql.as_slice(), b"\nSELECT * FROM no_such_table;\n"].concat();
    let before = checksums(port, "shop_copy").await;
    exec(port, "shop_copy", "UPDATE customers SET name = 'cambiado'").await;
    let changed = checksums(port, "shop_copy").await;
    assert_ne!(before, changed);
    let err = restore(
        port,
        "shop_copy",
        PgRestoreMode::ReplaceExisting,
        None,
        &broken,
    )
    .await
    .unwrap_err();
    assert!(!err.is_transient(), "{err:?}");
    assert_eq!(checksums(port, "shop_copy").await, changed, "rolled back");

    postgres::drop_database(&info(port), "shop_some")
        .await
        .unwrap();
    assert!(
        !postgres::database_exists(&info(port), "shop_some")
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires Docker (postgres:16) and pg_dump/psql"]
async fn postgres_errors_and_cancellation() {
    let (_pg, port) = start_postgres().await;
    exec(port, "postgres", "CREATE DATABASE big").await;
    exec(
        port,
        "big",
        "CREATE TABLE t (id int, pad text); \
         INSERT INTO t SELECT g, repeat(md5(g::text), 5) FROM generate_series(1, 100000) g;",
    )
    .await;

    let mut wrong = info(port);
    wrong.password = SecretString::from("wrong");
    let err = postgres::probe(&wrong).await.unwrap_err();
    assert!(matches!(err, EngineError::Auth(_)), "{err:?}");
    let mut out = Vec::new();
    let err = postgres::dump(
        &wrong,
        "big",
        &PgDumpOptions::default(),
        &mut out,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, EngineError::Auth(_)), "{err:?}");
    let err = postgres::dump(
        &info(port),
        "nope",
        &PgDumpOptions::default(),
        &mut out,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");
    let err = postgres::inspect(&info(port), "nope").await.unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");

    // Cancelling a dump kills pg_dump.
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let progress = move |p: arka_engines::Progress| {
        if p.bytes_done > 1024 * 1024 {
            trigger.cancel();
        }
    };
    let mut out = Vec::new();
    let err = postgres::dump(
        &info(port),
        "big",
        &PgDumpOptions::default(),
        &mut out,
        &progress,
        &cancel,
    )
    .await
    .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");

    // Cancelling a restore rolls it back.
    let (sql, _) = dump_to_vec(port, "big", &PgDumpOptions::default()).await;
    exec(port, "postgres", "CREATE DATABASE big_copy").await;
    let cancel = CancellationToken::new();
    let trigger = cancel.clone();
    let progress = move |p: arka_engines::Progress| {
        if p.bytes_done > 2 * 1024 * 1024 {
            trigger.cancel();
        }
    };
    let err = postgres::restore(
        &info(port),
        "big_copy",
        &PgRestoreOptions {
            mode: PgRestoreMode::ReplaceExisting,
            tables: None,
        },
        sql.as_slice(),
        &progress,
        &cancel,
        &AtomicBool::new(false),
    )
    .await
    .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    let mut c = PgConnection::connect(&url(port, "big_copy")).await.unwrap();
    let n: i64 = sqlx::query("SELECT count(*) FROM pg_tables WHERE schemaname = 'public'")
        .fetch_one(&mut c)
        .await
        .unwrap()
        .get(0);
    assert_eq!(n, 0, "nothing of a cancelled restore remains");
}
