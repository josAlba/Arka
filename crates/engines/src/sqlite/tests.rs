use super::*;

fn token() -> CancellationToken {
    CancellationToken::new()
}

/// RUSTSEC-2026-0459: the SQLite that Arka bundles must be 3.54 or newer.
#[test]
fn bundled_sqlite_is_at_least_3_54() {
    let dir = tempfile::tempdir().unwrap();
    let conn = Connection::open(dir.path().join("version.db")).unwrap();
    let version: String = conn
        .query_row("SELECT sqlite_version()", [], |r| r.get(0))
        .unwrap();
    assert_eq!(version, rusqlite::version());
    let parts: Vec<u32> = version
        .split('.')
        .map(|p| p.parse::<u32>().unwrap())
        .collect();
    assert!(
        parts.as_slice() >= [3u32, 54, 0].as_slice(),
        "bundled SQLite {version} is older than 3.54 (RUSTSEC-2026-0459)"
    );
}

/// A database with the difficult cases: a rowid table with every type, a WITHOUT ROWID table,
/// a generated column, an index, a view, a trigger and an AUTOINCREMENT sequence.
fn sample(path: &Path) {
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA user_version = 7;
         CREATE TABLE items (
             id INTEGER PRIMARY KEY AUTOINCREMENT,
             name TEXT NOT NULL,
             price REAL,
             qty INTEGER,
             photo BLOB,
             total REAL GENERATED ALWAYS AS (price * qty) VIRTUAL
         );
         CREATE INDEX items_by_name ON items (name);
         CREATE TABLE tags (tag TEXT PRIMARY KEY, uses INTEGER) WITHOUT ROWID;
         CREATE VIEW cheap AS SELECT name FROM items WHERE price < 2;
         CREATE TABLE log (msg TEXT);
         CREATE TRIGGER items_log AFTER INSERT ON items BEGIN
             INSERT INTO log VALUES ('added ' || new.name);
         END;",
    )
    .unwrap();
    let mut insert = conn
        .prepare("INSERT INTO items (name, price, qty, photo) VALUES (?1, ?2, ?3, ?4)")
        .unwrap();
    for i in 0..500 {
        let photo: Option<Vec<u8>> =
            (i % 3 == 0).then(|| vec![0, 1, 2, u8::try_from(i % 250).unwrap()]);
        insert
            .execute(rusqlite::params![
                format!("item ñ 😀 {i}"),
                f64::from(i) / 10.0,
                i,
                photo
            ])
            .unwrap();
    }
    conn.execute_batch("INSERT INTO tags VALUES ('a', 1), ('b', NULL);")
        .unwrap();
}

#[test]
fn a_snapshot_has_the_same_rows_and_hashes_as_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("app.db");
    sample(&source);
    let copy = dir.path().join("copy.sqlite");
    snapshot(&source, &copy).unwrap();
    assert!(has_header(&copy).unwrap());
    check(&copy).unwrap();
    let a = describe(&source, true, None, &token()).unwrap();
    let b = describe(&copy, true, None, &token()).unwrap();
    // `VACUUM INTO` writes the tables before the views, so compare by name.
    let by_name = |tables: &[SqliteTable]| {
        let mut sorted = tables.to_vec();
        sorted.sort_by(|x, y| x.name.cmp(&y.name));
        sorted
    };
    assert_eq!(by_name(&a.tables), by_name(&b.tables));
    assert_eq!(b.user_version, 7);
    let items = b.tables.iter().find(|t| t.name == "items").unwrap();
    assert_eq!(items.rows, Some(500));
    assert!(items.sha256.as_ref().is_some_and(|h| h.len() == 64));
    assert!(items.create_sql.contains("GENERATED ALWAYS"));
    let log = b.tables.iter().find(|t| t.name == "log").unwrap();
    assert_eq!(log.rows, Some(500), "the trigger wrote one row per item");
    let view = b.tables.iter().find(|t| t.name == "cheap").unwrap();
    assert_eq!((view.kind, view.rows), ("view", None));
    assert!(
        b.objects
            .iter()
            .any(|o| o.kind == "trigger" && o.name == "items_log")
    );
    // sqlite_sequence is internal: never listed.
    assert!(!b.tables.iter().any(|t| t.name.starts_with("sqlite_")));
    assert_eq!(b.rows(), 500 + 2 + 500);
}

#[test]
fn hashes_change_when_a_row_changes() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("app.db");
    sample(&source);
    let before = describe(&source, true, Some(&["tags".to_owned()]), &token()).unwrap();
    assert_eq!(before.tables.len(), 1);
    Connection::open(&source)
        .unwrap()
        .execute("UPDATE tags SET uses = 2 WHERE tag = 'a'", [])
        .unwrap();
    let after = describe(&source, true, Some(&["tags".to_owned()]), &token()).unwrap();
    assert_eq!(before.tables[0].rows, after.tables[0].rows);
    assert_ne!(before.tables[0].sha256, after.tables[0].sha256);
}

#[test]
fn a_file_that_is_not_a_database_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("notes.db");
    std::fs::write(&text, "hello, this is not SQLite").unwrap();
    assert!(matches!(
        snapshot(&text, &dir.path().join("x")),
        Err(EngineError::InvalidInput(_))
    ));
    let empty = dir.path().join("empty.db");
    std::fs::write(&empty, "").unwrap();
    assert!(matches!(
        describe(&empty, false, None, &token()),
        Err(EngineError::InvalidInput(_))
    ));
    assert!(matches!(
        snapshot(&dir.path().join("missing.db"), &dir.path().join("y")),
        Err(EngineError::NotFound(_))
    ));
}

#[test]
fn some_tables_go_into_a_new_file_and_replace_tables_of_another() {
    let dir = tempfile::tempdir().unwrap();
    let version = dir.path().join("version.sqlite");
    sample(&version);
    let only = dir.path().join("only.sqlite");
    let copied = copy_tables(
        &version,
        &only,
        &["items".to_owned(), "missing".to_owned()],
        &token(),
    )
    .unwrap();
    assert_eq!(copied, vec!["items".to_owned()]);
    let d = describe(&only, true, None, &token()).unwrap();
    assert_eq!(d.tables.len(), 1);
    assert_eq!(d.user_version, 7);
    let original = describe(&version, true, Some(&["items".to_owned()]), &token()).unwrap();
    assert_eq!(d.tables[0].sha256, original.tables[0].sha256);
    assert!(copy_tables(&version, &only, &["tags".to_owned()], &token()).is_err());

    // The current database lost its tags; the version brings them back, the rest stays.
    let current = dir.path().join("current.sqlite");
    sample(&current);
    let conn = Connection::open(&current).unwrap();
    conn.execute_batch("DELETE FROM tags; INSERT INTO log VALUES ('kept');")
        .unwrap();
    drop(conn);
    replace_tables(&current, &version, &["tags".to_owned()], &token()).unwrap();
    let rows = count_rows(&current, &["tags".to_owned(), "log".to_owned()]).unwrap();
    assert_eq!(rows, vec![("tags".to_owned(), 2), ("log".to_owned(), 501)]);
}

#[test]
fn a_downloaded_wal_is_folded_into_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("live.db");
    sample(&live);
    // A writer keeps its connection open: the last rows live only in the WAL.
    let writer = Connection::open(&live).unwrap();
    writer
        .execute_batch("PRAGMA wal_autocheckpoint = 0; INSERT INTO tags VALUES ('c', 3);")
        .unwrap();
    let downloaded = dir.path().join("remote.sqlite");
    std::fs::copy(&live, &downloaded).unwrap();
    std::fs::copy(
        dir.path().join("live.db-wal"),
        dir.path().join("remote.sqlite-wal"),
    )
    .unwrap();
    let target = dir.path().join("snap.sqlite");
    recover_into(&downloaded, &target).unwrap();
    assert_eq!(
        count_rows(&target, &["tags".to_owned()]).unwrap(),
        vec![("tags".to_owned(), 3)]
    );
    drop(writer);
}

#[test]
fn a_snapshot_under_a_concurrent_writer_is_consistent() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("live.db");
    {
        let conn = Connection::open(&live).unwrap();
        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             CREATE TABLE a (n INTEGER); CREATE TABLE b (n INTEGER);",
        )
        .unwrap();
    }
    // The writer inserts the same row in both tables in one transaction: every consistent
    // copy has as many rows in `a` as in `b`.
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let live = live.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            let conn = Connection::open(&live).unwrap();
            conn.busy_timeout(Duration::from_secs(5)).unwrap();
            let mut n = 0i64;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                conn.execute_batch(&format!(
                    "BEGIN; INSERT INTO a VALUES ({n}); INSERT INTO b VALUES ({n}); COMMIT;"
                ))
                .unwrap();
                n += 1;
            }
            n
        })
    };
    for i in 0..8 {
        let copy = dir.path().join(format!("copy-{i}.sqlite"));
        snapshot(&live, &copy).unwrap();
        let rows = count_rows(&copy, &["a".to_owned(), "b".to_owned()]).unwrap();
        assert_eq!(rows[0].1, rows[1].1, "copy {i} is inconsistent: {rows:?}");
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    assert!(writer.join().unwrap() > 0);
}

#[tokio::test]
async fn async_wrappers_run_and_cancel() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("app.db");
    sample(&source);
    let copy = dir.path().join("copy.sqlite");
    snapshot_async(source.clone(), copy.clone(), &token())
        .await
        .unwrap();
    let d = describe_async(copy, false, None, &token()).await.unwrap();
    assert!(
        d.tables
            .iter()
            .all(|t| t.sha256.is_none() || t.kind == "view")
    );
    let cancelled = token();
    cancelled.cancel();
    assert!(matches!(
        describe_async(source, true, None, &cancelled).await,
        Err(EngineError::Cancelled)
    ));
}

#[test]
fn schema_sql_reaches_outside_only_through_forbidden_statements() {
    assert!(safe_schema_sql("CREATE TABLE t (x INTEGER)"));
    assert!(safe_schema_sql("CREATE VIRTUAL TABLE f USING fts5(body)"));
    assert!(safe_schema_sql(
        "CREATE TRIGGER tr AFTER INSERT ON t BEGIN UPDATE t SET x = 1; END;"
    ));
    // Comments and literals are kept in the schema: they are not statements.
    let conn = rusqlite::Connection::open_in_memory().unwrap();
    for ok in [
        "CREATE TABLE a (id INTEGER, -- the key; never reused, see PRAGMA docs\n sep TEXT DEFAULT ';')",
        "CREATE TABLE b (attach TEXT, vacuum INTEGER)",
    ] {
        create(&conn, ok, "t").unwrap();
    }
    // Nothing runs after the first statement.
    assert!(create(&conn, "CREATE TABLE c (x); DROP TABLE a", "c").is_err());
    assert!(create(&conn, "CREATE TABLE d (x); ATTACH DATABASE 'x' AS y", "d").is_err());
    let tables: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name = 'a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
    assert!(!safe_schema_sql("PRAGMA writable_schema = 1"));
    assert!(!safe_schema_sql(
        "CREATE VIRTUAL TABLE f USING malicious_module(x)"
    ));
}
