#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_application::dto::DbEngine;
use arka_application::ports::{
    BrowseTableRequest, ColumnFilter, ColumnKind, ConvertOptions, DumpConverter, ExplorerWorkspace,
    FilterOp, QueryLimits, QueryOutcome, SortKey, SqlCell, SqlSandbox, SqlValue, TransferContext,
};
use tokio_util::sync::CancellationToken;

use super::*;
use crate::repository::{LocalStorage, StoreConfig};

const DUMP: &str = r#"CREATE TABLE `customers` (
  `id` bigint unsigned NOT NULL,
  `name` varchar(100) NOT NULL,
  `price` decimal(12,2) DEFAULT NULL,
  `photo` blob,
  `meta` json,
  PRIMARY KEY (`id`)
) ENGINE=InnoDB;
INSERT INTO `customers` (`id`,`name`,`price`,`photo`,`meta`) VALUES (1,'Ana','9.50',0x89504E470D0A1A0A0000,'{\"a\":1}'),(2,'Luis','10.00',NULL,NULL),(3,'Eva 50%','100.25',NULL,NULL),(18446744073709551615,'Max',NULL,NULL,NULL);
"#;

async fn converted(dir: &Path) -> PathBuf {
    let db = dir.join("x.sqlite");
    let ctx = TransferContext::detached(CancellationToken::new());
    let report = EngineDumpConverter::mysql()
        .convert(
            Box::new(futures::io::Cursor::new(DUMP.as_bytes().to_vec())),
            &db,
            &ConvertOptions::default(),
            &ctx,
        )
        .await
        .unwrap();
    assert_eq!(report.tables[0].rows, 4);
    assert_eq!(report.tables[0].columns[2].kind, ColumnKind::Decimal);
    db
}

fn limits(timeout: Duration, max_rows: u64) -> QueryLimits {
    QueryLimits {
        timeout,
        max_rows,
        cell_limit: 2_000,
        cancel: CancellationToken::new(),
    }
}

fn text(c: &SqlCell) -> &str {
    match c {
        SqlCell::Text { value, .. } => value,
        other => panic!("text expected, got {other:?}"),
    }
}

#[tokio::test]
async fn the_converters_know_their_engine() {
    assert!(EngineDumpConverter::mysql().supports(DbEngine::Mysql));
    assert!(!EngineDumpConverter::mysql().supports(DbEngine::Postgres));
    assert!(EngineDumpConverter::postgres().supports(DbEngine::Postgres));
    let all = default_converters();
    assert!(all.get(DbEngine::Mysql).is_some());
    assert!(
        all.get(DbEngine::Sqlite).is_some(),
        "SQLite versions open as they are"
    );
}

#[tokio::test]
async fn writes_are_rejected_and_nothing_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let db = converted(tmp.path()).await;
    let sandbox = SqliteSandbox::new();
    for sql in [
        "INSERT INTO customers (id, name) VALUES (9, 'x')",
        "update customers set name = 'x'",
        "DELETE FROM customers",
        "DROP TABLE customers",
        "CREATE TABLE t (a)",
        "ATTACH DATABASE '/tmp/evil.db' AS evil",
        "VACUUM INTO '/tmp/copy.db'",
        "PRAGMA query_only = OFF",
        "WITH x AS (SELECT 1) INSERT INTO customers (id, name) SELECT 10, 'y' FROM x",
        "  -- comment\n  REPLACE INTO customers (id, name) VALUES (1, 'z')",
    ] {
        let r = sandbox
            .query(&db, sql, &limits(Duration::from_secs(5), 100))
            .await
            .unwrap();
        assert!(
            matches!(r.outcome, QueryOutcome::ReadOnly(_)),
            "{sql}: {:?}",
            r.outcome
        );
    }
    let r = sandbox
        .query(
            &db,
            "SELECT count(*), group_concat(name) FROM customers",
            &limits(Duration::from_secs(5), 100),
        )
        .await
        .unwrap();
    assert_eq!(r.outcome, QueryOutcome::Rows);
    assert_eq!(r.rows[0][0], SqlCell::Integer(4));
    assert_eq!(text(&r.rows[0][1]), "Ana,Luis,Eva 50%,Max");
    // Reading pragmas, errors and several statements.
    let r = sandbox
        .query(
            &db,
            "PRAGMA table_info(customers)",
            &limits(Duration::from_secs(5), 100),
        )
        .await
        .unwrap();
    assert_eq!(r.rows.len(), 5);
    let r = sandbox
        .query(
            &db,
            "SELECT * FROM nope",
            &limits(Duration::from_secs(5), 100),
        )
        .await
        .unwrap();
    assert!(matches!(r.outcome, QueryOutcome::Error(m) if m.contains("no such table")));
    let r = sandbox
        .query(
            &db,
            "SELECT 1; SELECT 2",
            &limits(Duration::from_secs(5), 100),
        )
        .await
        .unwrap();
    assert!(matches!(r.outcome, QueryOutcome::Error(_)));
}

const SLOW: &str =
    "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c) SELECT count(*) FROM c";

#[tokio::test]
async fn a_statement_stops_at_its_time_limit() {
    let tmp = tempfile::tempdir().unwrap();
    let db = converted(tmp.path()).await;
    let started = Instant::now();
    let r = SqliteSandbox::new()
        .query(&db, SLOW, &limits(Duration::from_millis(300), 10))
        .await
        .unwrap();
    assert_eq!(r.outcome, QueryOutcome::Timeout);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn detener_interrupts_a_running_statement() {
    let tmp = tempfile::tempdir().unwrap();
    let db = converted(tmp.path()).await;
    let l = limits(Duration::from_secs(60), 10);
    let cancel = l.cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        cancel.cancel();
    });
    let started = Instant::now();
    let r = SqliteSandbox::new().query(&db, SLOW, &l).await.unwrap();
    assert_eq!(r.outcome, QueryOutcome::Stopped);
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[tokio::test]
async fn the_row_limit_cuts_the_result() {
    let tmp = tempfile::tempdir().unwrap();
    let db = converted(tmp.path()).await;
    let r = SqliteSandbox::new()
        .query(
            &db,
            "WITH RECURSIVE c(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM c LIMIT 50000) SELECT x, printf('%.3000c', 'a') FROM c",
            &QueryLimits {
                cell_limit: 10,
                ..limits(Duration::from_secs(10), 100)
            },
        )
        .await
        .unwrap();
    assert_eq!(r.outcome, QueryOutcome::Rows);
    assert_eq!(r.rows.len(), 100);
    assert!(r.truncated);
    assert_eq!(
        r.rows[0][1],
        SqlCell::Text {
            value: "a".repeat(10),
            full_chars: Some(3000)
        }
    );
}

#[tokio::test]
async fn pages_sort_and_filter() {
    let tmp = tempfile::tempdir().unwrap();
    let db = converted(tmp.path()).await;
    let sandbox = SqliteSandbox::new();
    let tables = sandbox.tables(&db).await.unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!(tables[0].rows, 4);
    assert!(tables[0].bytes.is_some_and(|b| b > 0));
    let req = |sort: Vec<SortKey>, filters: Vec<ColumnFilter>| BrowseTableRequest {
        table: "customers".into(),
        sort,
        filters,
        offset: 0,
        limit: 50,
        cell_limit: 100,
    };
    // Decimals sort as numbers, not as text ('10.00' > '9.50').
    let page = sandbox
        .browse(
            &db,
            &req(
                vec![SortKey {
                    column: "price".into(),
                    descending: true,
                    numeric: true,
                }],
                vec![ColumnFilter {
                    column: "price".into(),
                    op: FilterOp::Greater,
                    value: Some("9".into()),
                    numeric: true,
                }],
            ),
        )
        .await
        .unwrap();
    assert_eq!(page.total, 3);
    let names: Vec<&str> = page.rows.iter().map(|r| text(&r.cells[1])).collect();
    assert_eq!(names, ["Eva 50%", "Luis", "Ana"]);
    // LIKE escapes % and _.
    let page = sandbox
        .browse(
            &db,
            &req(
                vec![],
                vec![ColumnFilter {
                    column: "name".into(),
                    op: FilterOp::Contains,
                    value: Some("50%".into()),
                    numeric: false,
                }],
            ),
        )
        .await
        .unwrap();
    assert_eq!(page.total, 1);
    // The unsigned id above 2^63 keeps every digit and sorts last.
    let page = sandbox
        .browse(
            &db,
            &req(
                vec![SortKey {
                    column: "id".into(),
                    descending: false,
                    numeric: true,
                }],
                vec![ColumnFilter {
                    column: "photo".into(),
                    op: FilterOp::IsNull,
                    value: None,
                    numeric: false,
                }],
            ),
        )
        .await
        .unwrap();
    assert_eq!(page.total, 3);
    assert_eq!(text(&page.rows[2].cells[0]), "18446744073709551615");
    // A whole cell: the BLOB of the first row.
    let all = sandbox.browse(&db, &req(vec![], vec![])).await.unwrap();
    let rowid = all.rows[0].rowid.unwrap();
    assert!(matches!(
        &all.rows[0].cells[3],
        SqlCell::Blob { size: 10, .. }
    ));
    let cell = sandbox
        .cell(&db, "customers", rowid, "photo")
        .await
        .unwrap();
    assert_eq!(
        cell,
        Some(SqlValue::Blob(vec![
            0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0
        ]))
    );
    assert_eq!(
        sandbox.cell(&db, "customers", 999, "photo").await.unwrap(),
        None
    );
}

#[tokio::test]
async fn the_workspace_is_private_and_cleaned() {
    let tmp = tempfile::tempdir().unwrap();
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(tmp.path().join("repo")).with_staging(tmp.path().join("staging")),
    ));
    let ws = LocalExplorerWorkspace::new(storage);
    let id = "01936f6e-0000-7000-8000-000000000001";
    let db = ws.database(id).await.unwrap();
    assert_eq!(
        db,
        tmp.path()
            .join("staging")
            .join(EXPLORE_DIR)
            .join(format!("{id}.sqlite"))
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(db.parent().unwrap())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    std::fs::write(&db, b"x").unwrap();
    std::fs::write(db.with_extension("sqlite-journal"), b"x").unwrap();
    assert_eq!(ws.size(id).await.unwrap().map(|b| b.bytes()), Some(1));
    assert!(ws.free_space().await.unwrap().bytes() > 0);
    ws.remove(id).await.unwrap();
    assert!(!db.exists());
    ws.remove(id).await.unwrap();
    // Ids never escape the folder.
    assert!(ws.database("../evil").await.is_err());
    // Start-up: every leftover goes.
    std::fs::write(&db, b"x").unwrap();
    std::fs::write(db.with_file_name("other.sqlite"), b"x").unwrap();
    assert_eq!(ws.purge().await.unwrap(), 2);
    assert_eq!(ws.purge().await.unwrap(), 0);
}
