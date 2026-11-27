//! Contract battery of the connector ports (AGENTS.md §4.4 "L"): every implementation of
//! `FileSource`, `FileWriter`, `DatabaseDumper`, `DatabaseRestorer` and `AccessTester` must
//! behave the same. The fixtures prepare the data the battery expects:
//!
//! - files: `<root>/index.php` = `<?php echo 1;`, `<root>/src/app/a.php` = `a`;
//! - databases: `<db>` with a table `customers` with rows.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};

use arka_application::dto::EntryKind;
use arka_application::ports::{
    AccessTester, ConnectorErrorKind, DatabaseDumper, DatabaseRestorer, EntryMeta, FileFilter,
    FileSource, FileWriter, ResolvedAccess, TransferContext,
};
use arka_domain::restore::DbRestoreMode;
use arka_domain::tasks::{DbName, RemotePath, TableFilter, TableSelection};
use chrono::{DateTime, Utc};
use futures::StreamExt;
use futures::io::{AsyncReadExt, Cursor};
use tokio_util::sync::CancellationToken;

fn all() -> FileFilter {
    FileFilter {
        include: vec![],
        exclude: vec![],
        follow_symlinks: false,
    }
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

async fn read_all(source: &dyn FileSource, conn: &ResolvedAccess, path: &str) -> Vec<u8> {
    let mut reader = source.open(conn, path).await.unwrap();
    let mut out = Vec::new();
    reader.read_to_end(&mut out).await.unwrap();
    out
}

/// `FileSource`: recursive listing (relative paths, kinds, sizes), one level, streaming
/// reads, a missing file is `NotFound`, and the cancellation is honoured.
pub async fn file_source(source: &dyn FileSource, conn: &ResolvedAccess, root: &str) {
    assert!(source.supports(conn.kind()));
    let root_path = RemotePath::new(root).unwrap();
    let entries: Vec<_> = source
        .list(conn, &root_path, &all(), &CancellationToken::new())
        .await
        .unwrap()
        .collect()
        .await;
    let ok: Vec<_> = entries.into_iter().filter_map(Result::ok).collect();
    let index = ok
        .iter()
        .find(|e| e.relative == "index.php")
        .expect("index.php listed");
    assert_eq!((index.kind, index.size), (EntryKind::File, 13));
    assert!(index.path.ends_with("/index.php"));
    assert!(
        ok.iter()
            .any(|e| e.relative == "src" && e.kind == EntryKind::Directory)
    );
    assert!(
        ok.iter()
            .any(|e| e.relative == "src/app/a.php" && e.size == 1)
    );
    assert!(ok.iter().all(|e| !e.relative.starts_with('/')));
    // Twice the same listing (deterministic).
    let again: Vec<_> = source
        .list(conn, &root_path, &all(), &CancellationToken::new())
        .await
        .unwrap()
        .filter_map(|e| async move { e.ok() })
        .map(|e| e.relative)
        .collect()
        .await;
    assert_eq!(
        again,
        ok.iter().map(|e| e.relative.clone()).collect::<Vec<_>>()
    );

    let level = source.read_dir(conn, &root_path).await.unwrap();
    assert!(level.iter().any(|e| e.relative == "index.php"));
    assert!(level.iter().all(|e| !e.relative.contains('/')), "one level");

    assert_eq!(read_all(source, conn, &index.path).await, b"<?php echo 1;");
    // A reader dropped half way does not break the next one.
    let mut half = source.open(conn, &index.path).await.unwrap();
    let mut two = [0u8; 2];
    half.read_exact(&mut two).await.unwrap();
    drop(half);
    let a = ok.iter().find(|e| e.relative == "src/app/a.php").unwrap();
    assert_eq!(read_all(source, conn, &a.path).await, b"a");

    let missing = format!("{root}/no-such-file.txt");
    let err = source
        .open(conn, &missing)
        .await
        .err()
        .expect("missing file");
    assert_eq!(err.kind, ConnectorErrorKind::NotFound, "{err:?}");
    let err = source
        .list(
            conn,
            &RemotePath::new(format!("{root}/no-such-dir")).unwrap(),
            &all(),
            &CancellationToken::new(),
        )
        .await
        .err()
        .expect("missing root");
    assert_eq!(err.kind, ConnectorErrorKind::NotFound, "{err:?}");

    let cancelled = CancellationToken::new();
    cancelled.cancel();
    // A listing that finished before looking at the token is fine too.
    if let Err(e) = source.list(conn, &root_path, &all(), &cancelled).await {
        assert!(e.is_cancelled(), "{e:?}");
    }
}

/// `FileWriter`: `check_writable` creates the folder, `exists`, `create_dir_all`, atomic
/// writes with date (and permissions), replacing a file, and a cancelled write leaves nothing.
pub async fn file_writer(writer: &dyn FileWriter, conn: &ResolvedAccess, dir: &str) {
    assert!(writer.supports(conn.kind()));
    let dir_path = RemotePath::new(dir).unwrap();
    writer.check_writable(conn, &dir_path).await.unwrap();
    assert!(
        writer
            .exists(conn, &dir_path)
            .await
            .unwrap()
            .unwrap()
            .is_dir
    );
    let sub = RemotePath::new(format!("{dir}/a/b")).unwrap();
    writer.create_dir_all(conn, &sub).await.unwrap();
    writer.create_dir_all(conn, &sub).await.unwrap();
    let file = RemotePath::new(format!("{dir}/a/b/r é.txt")).unwrap();
    assert_eq!(writer.exists(conn, &file).await.unwrap(), None);
    let modified = DateTime::<Utc>::from_timestamp(1_700_000_000, 0);
    let progress = Arc::new(Mutex::new(0u64));
    let seen = progress.clone();
    let tctx = TransferContext::new(CancellationToken::new(), move |t| {
        *seen.lock().unwrap() = t.bytes
    });
    let n = writer
        .write_atomic(
            conn,
            &file,
            &EntryMeta {
                size: Some(5),
                modified,
                unix_mode: Some(0o640),
            },
            Box::new(Cursor::new(b"hello".to_vec())),
            &tctx,
        )
        .await
        .unwrap();
    assert_eq!(n, 5);
    assert_eq!(*progress.lock().unwrap(), 5, "progress reported");
    let st = writer.exists(conn, &file).await.unwrap().unwrap();
    assert_eq!((st.is_dir, st.size, st.modified), (false, 5, modified));
    let n = writer
        .write_atomic(
            conn,
            &file,
            &EntryMeta {
                size: None,
                modified: None,
                unix_mode: None,
            },
            Box::new(Cursor::new(b"replaced!".to_vec())),
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!(n, 9);
    assert_eq!(writer.exists(conn, &file).await.unwrap().unwrap().size, 9);
    let never = RemotePath::new(format!("{dir}/a/b/never.txt")).unwrap();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = writer
        .write_atomic(
            conn,
            &never,
            &EntryMeta {
                size: None,
                modified: None,
                unix_mode: None,
            },
            Box::new(Cursor::new(vec![7u8; 100_000])),
            &TransferContext::detached(cancel),
        )
        .await
        .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    assert_eq!(writer.exists(conn, &never).await.unwrap(), None);
}

/// `AccessTester`: connects and reports a latency (and a version when it has one).
pub async fn tester(tester: &dyn AccessTester, conn: &ResolvedAccess) {
    assert!(tester.supports(conn.kind()));
    let report = tester.test(conn).await.unwrap();
    assert!(report.latency_ms < 30_000);
}

/// `DatabaseDumper`: lists `db`, inspects its tables, estimates, dumps with statistics,
/// refuses a missing database (`NotFound`) and honours the cancellation.
pub async fn dumper(dumper: &dyn DatabaseDumper, conn: &ResolvedAccess, db: &str) -> Vec<u8> {
    assert!(dumper.supports(conn.kind()));
    let name = DbName::new(db).unwrap();
    let dbs = dumper.list_databases(conn).await.unwrap();
    assert!(dbs.iter().any(|d| d.name == db), "{dbs:?}");
    let catalog = dumper.inspect(conn, &name).await.unwrap();
    assert!(
        catalog.tables.iter().any(|t| t.name == "customers"),
        "{catalog:?}"
    );
    assert!(!catalog.server_version.is_empty());
    dumper
        .estimate(conn, &name, &TableSelection::all())
        .await
        .unwrap();
    let mut out: Vec<u8> = Vec::new();
    let stats = dumper
        .dump(
            conn,
            &name,
            &TableSelection::all(),
            &mut futures::io::Cursor::new(&mut out),
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!(stats.bytes, out.len() as u64);
    assert!(stats.tables > 0 && stats.rows > 0, "{stats:?}");
    assert!(
        stats
            .per_table
            .iter()
            .any(|t| t.name == "customers" && t.rows > 0)
    );
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("customers"));

    let missing = DbName::new("arka_no_such_db").unwrap();
    let mut sink: Vec<u8> = Vec::new();
    let err = dumper
        .dump(
            conn,
            &missing,
            &TableSelection::all(),
            &mut futures::io::Cursor::new(&mut sink),
            &ctx(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::NotFound, "{err:?}");

    let cancel = CancellationToken::new();
    cancel.cancel();
    let err = dumper
        .dump(
            conn,
            &name,
            &TableSelection::all(),
            &mut futures::io::Cursor::new(&mut sink),
            &TransferContext::detached(cancel),
        )
        .await
        .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    out
}

/// `DatabaseRestorer`: `CreateNew` into a new database (rows counted), `ReplaceExisting`
/// over it, `CreateNew` over an existing one refused, and `drop_database`.
pub async fn restorer(
    restorer: &dyn DatabaseRestorer,
    conn: &ResolvedAccess,
    sql: &[u8],
    copy: &str,
) {
    assert!(restorer.supports(conn.kind()));
    let name = DbName::new(copy).unwrap();
    assert!(!restorer.database_exists(conn, &name).await.unwrap());
    let stats = restorer
        .restore(
            conn,
            &name,
            &DbRestoreMode::CreateNew,
            &TableFilter::All,
            Box::new(Cursor::new(sql.to_vec())),
            &ctx(),
        )
        .await
        .unwrap();
    assert!(stats.tables.iter().any(|t| t == "customers"), "{stats:?}");
    assert_eq!(stats.bytes, sql.len() as u64);
    assert!(restorer.database_exists(conn, &name).await.unwrap());
    let rows = restorer
        .count_rows(conn, &name, &["customers".to_owned()])
        .await
        .unwrap();
    assert!(
        matches!(rows.as_slice(), [(t, n)] if t == "customers" && *n > 0),
        "{rows:?}"
    );
    restorer
        .restore(
            conn,
            &name,
            &DbRestoreMode::ReplaceExisting {
                confirmed_name: name.clone(),
            },
            &TableFilter::All,
            Box::new(Cursor::new(sql.to_vec())),
            &ctx(),
        )
        .await
        .unwrap();
    assert_eq!(
        restorer
            .count_rows(conn, &name, &["customers".to_owned()])
            .await
            .unwrap(),
        rows
    );
    let err = restorer
        .restore(
            conn,
            &name,
            &DbRestoreMode::CreateNew,
            &TableFilter::All,
            Box::new(Cursor::new(sql.to_vec())),
            &ctx(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind, ConnectorErrorKind::InvalidInput, "{err:?}");
    restorer.drop_database(conn, &name).await.unwrap();
    assert!(!restorer.database_exists(conn, &name).await.unwrap());
}
