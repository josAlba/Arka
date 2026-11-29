use std::time::Duration;

use arka_application::ports::{DatabaseDumper, DatabaseRestorer, ResolvedAccess, TransferContext};
use arka_domain::inventory::{Access, Host};
use arka_domain::restore::DbRestoreMode;
use arka_domain::shared::ServerId;
use arka_domain::tasks::{DbName, RemotePath, TableFilter, TableName, TableSelection};
use tokio_util::sync::CancellationToken;

use super::SqliteConnector;

fn local(path: &std::path::Path) -> ResolvedAccess {
    ResolvedAccess::new(
        ServerId::new(),
        Host::parse("localhost").unwrap(),
        Access::local(),
        Duration::from_secs(5),
        Vec::new(),
    )
    .with_sqlite_file(RemotePath::new(path.to_str().unwrap()).unwrap())
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

fn seed(path: &std::path::Path) {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         CREATE TABLE orders (id INTEGER PRIMARY KEY, total REAL, note TEXT);
         CREATE TABLE customers (id INTEGER PRIMARY KEY, name TEXT);
         CREATE INDEX orders_total ON orders (total);
         CREATE VIEW big AS SELECT * FROM orders WHERE total > 50;",
    )
    .unwrap();
    for i in 0..200 {
        conn.execute(
            "INSERT INTO orders (total, note) VALUES (?1, ?2)",
            rusqlite::params![f64::from(i), format!("pedido {i} — ñ")],
        )
        .unwrap();
    }
    conn.execute_batch("INSERT INTO customers (name) VALUES ('Ana'), ('Luis');")
        .unwrap();
}

fn checksum(path: &std::path::Path, table: &str) -> (u64, String) {
    let d = arka_engines::sqlite::describe(
        path,
        true,
        Some(&[table.to_owned()]),
        &CancellationToken::new(),
    )
    .unwrap();
    (
        d.tables[0].rows.unwrap(),
        d.tables[0].sha256.clone().unwrap(),
    )
}

#[tokio::test]
async fn dump_and_restore_round_trip_keeps_rows_and_checksums() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("shop.db");
    seed(&source);
    let connector = SqliteConnector::with_work_root(dir.path().join("work"));
    let conn = local(&source);
    let db = DbName::new("shop.db").unwrap();

    let catalog = connector.inspect(&conn, &db).await.unwrap();
    assert_eq!(catalog.tables.len(), 3);
    assert_eq!(
        catalog
            .tables
            .iter()
            .find(|t| t.name == "orders")
            .unwrap()
            .rows,
        Some(200)
    );
    assert!(
        connector
            .estimate(&conn, &db, &TableSelection::all())
            .await
            .unwrap()
            .bytes()
            > 0
    );

    let mut out: Vec<u8> = Vec::new();
    let mut writer = futures::io::Cursor::new(&mut out);
    let stats = connector
        .dump(&conn, &db, &TableSelection::all(), &mut writer, &ctx())
        .await
        .unwrap();
    assert!(connector.dump_file_name(&db).ends_with(".sqlite"));
    assert_eq!(stats.tables, 2);
    assert_eq!(stats.rows, 202);
    assert!(stats.warnings.is_empty());
    assert_eq!(stats.bytes, out.len() as u64);
    assert!(out.starts_with(arka_engines::sqlite::HEADER));
    let orders = stats.per_table.iter().find(|t| t.name == "orders").unwrap();
    assert!(orders.detail.sha256.is_some());
    assert!(stats.objects.iter().any(|o| o.kind == "view"));
    // The work folder never stays.
    assert_eq!(
        std::fs::read_dir(dir.path().join("work")).unwrap().count(),
        0
    );

    // Restore as a new file.
    let restored = dir.path().join("restored").join("shop.db");
    let target = local(&restored);
    assert!(!connector.database_exists(&target, &db).await.unwrap());
    let result = connector
        .restore(
            &target,
            &db,
            &DbRestoreMode::CreateNew,
            &TableFilter::All,
            Box::new(futures::io::Cursor::new(out.clone())),
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!(result.tables.len(), 2);
    assert!(connector.database_exists(&target, &db).await.unwrap());
    assert_eq!(checksum(&source, "orders"), checksum(&restored, "orders"));
    assert_eq!(
        connector
            .count_rows(&target, &db, &["orders".to_owned(), "customers".to_owned()])
            .await
            .unwrap(),
        vec![("orders".to_owned(), 200), ("customers".to_owned(), 2)]
    );

    // Replace only one table of a database that changed since.
    let live = rusqlite::Connection::open(&source).unwrap();
    live.execute_batch("DELETE FROM customers; INSERT INTO orders (total) VALUES (1);")
        .unwrap();
    drop(live);
    let replace = DbRestoreMode::ReplaceExisting {
        confirmed_name: db.clone(),
    };
    connector
        .restore(
            &conn,
            &db,
            &replace,
            &TableFilter::Only(vec![TableName::new("customers").unwrap()]),
            Box::new(futures::io::Cursor::new(out.clone())),
            &ctx(),
        )
        .await
        .unwrap();
    let rows =
        arka_engines::sqlite::count_rows(&source, &["customers".to_owned(), "orders".to_owned()])
            .unwrap();
    assert_eq!(
        rows,
        vec![("customers".to_owned(), 2), ("orders".to_owned(), 201)]
    );
    assert!(
        !dir.path().join("shop.db-wal").exists(),
        "the old WAL is gone"
    );

    // Undo of a CreateNew.
    connector.drop_database(&target, &db).await.unwrap();
    assert!(!restored.exists());
}

#[tokio::test]
async fn a_damaged_version_is_refused_before_writing() {
    let dir = tempfile::tempdir().unwrap();
    let connector = SqliteConnector::with_work_root(dir.path().join("work"));
    let target_path = dir.path().join("x.db");
    let target = local(&target_path);
    let err = connector
        .restore(
            &target,
            &DbName::new("x.db").unwrap(),
            &DbRestoreMode::CreateNew,
            &TableFilter::All,
            Box::new(futures::io::Cursor::new(b"not a database".to_vec())),
            &ctx(),
        )
        .await
        .unwrap_err();
    assert!(err.to_string().contains("not a SQLite"), "{err}");
    assert!(!target_path.exists());
}

#[tokio::test]
async fn a_selection_keeps_some_tables_and_empties_excluded_data() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("shop.db");
    seed(&source);
    let connector = SqliteConnector::with_work_root(dir.path().join("work"));
    let selection = TableSelection::new(
        TableFilter::Only(vec![
            TableName::new("orders").unwrap(),
            TableName::new("customers").unwrap(),
        ]),
        vec![TableName::new("orders").unwrap()],
    )
    .unwrap();
    let mut out: Vec<u8> = Vec::new();
    let mut writer = futures::io::Cursor::new(&mut out);
    let stats = connector
        .dump(
            &local(&source),
            &DbName::new("shop.db").unwrap(),
            &selection,
            &mut writer,
            &ctx(),
        )
        .await
        .unwrap();
    let orders = stats.per_table.iter().find(|t| t.name == "orders").unwrap();
    assert_eq!(orders.rows, 0);
    assert_eq!(stats.rows, 2);
    assert!(
        !stats.objects.iter().any(|o| o.kind == "view"),
        "the view was not selected"
    );
}
