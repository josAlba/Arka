//! Native restore (`mysql_restore`) against MySQL 8.4 and MariaDB 11 in Docker: dump a
//! schema with hard types, views, triggers and routines → restore it with `CreateNew`,
//! `ReplaceExisting` and `Only(tables)` → `CHECKSUM TABLE` identical. Also: a definer that
//! does not exist is removed with a warning, cancellation, and classified errors.
//!
//! Requires Docker: `cargo test -p arka-engines -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use arka_engines::mysql_dump::{self, DumpOptions, MySqlConnInfo, TlsMode};
use arka_engines::mysql_restore::{self, RestoreMode, RestoreOptions};
use arka_engines::{CancellationToken, EngineError, NoProgress, Progress};
use mysql_async::prelude::Queryable;
use secrecy::SecretString;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const ROOT_PW: &str = "rootpw-Arka1";

#[derive(Clone, Copy, Debug)]
enum Flavor {
    MySql84,
    MariaDb11,
}

async fn start(flavor: Flavor) -> (ContainerAsync<GenericImage>, MySqlConnInfo) {
    let (name, tag, env) = match flavor {
        Flavor::MySql84 => ("mysql", "8.4", "MYSQL_ROOT_PASSWORD"),
        Flavor::MariaDb11 => ("mariadb", "11", "MARIADB_ROOT_PASSWORD"),
    };
    let container = GenericImage::new(name, tag)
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
    while let Err(e) = mysql_dump::probe(&info).await {
        assert!(
            Instant::now() < deadline,
            "{flavor:?} never became ready: {e}"
        );
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    (container, info)
}

async fn admin(info: &MySqlConnInfo) -> mysql_async::Conn {
    let opts = mysql_async::OptsBuilder::default()
        .ip_or_hostname(info.host.clone())
        .tcp_port(info.port)
        .user(Some("root"))
        .pass(Some(ROOT_PW))
        .prefer_socket(false);
    mysql_async::Conn::new(opts).await.unwrap()
}

async fn create_schema(c: &mut mysql_async::Conn) {
    let all_bytes: String = (0u8..=255).map(|b| format!("{b:02X}")).collect();
    let stmts = vec![
        "SET SESSION sql_mode = ''".to_owned(),
        "SET SESSION time_zone = '+00:00'".to_owned(),
        "CREATE DATABASE src CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci".to_owned(),
        "USE src".to_owned(),
        "CREATE TABLE hard (id INT AUTO_INCREMENT PRIMARY KEY, b BLOB, n_text TEXT NULL,
            dt DATETIME(6), zero_dt DATETIME DEFAULT '0000-00-00 00:00:00', dec1 DECIMAL(30,10),
            f FLOAT, j JSON NULL, emoji VARCHAR(100) CHARACTER SET utf8mb4,
            latin VARCHAR(50) CHARACTER SET latin1, bits BIT(10), e ENUM('a','b'), s SET('x','y'),
            big BIGINT UNSIGNED, n INT NULL, gen INT AS (n * 2) VIRTUAL) ENGINE=InnoDB"
            .to_owned(),
        format!(
            "INSERT INTO hard (b, n_text, dt, zero_dt, dec1, f, j, emoji, latin, bits, e, s, big, n) VALUES
             (UNHEX('{all_bytes}'), 'semi; colon -- dash # hash /* c */ ''q'' \"dq\" \\\\ bs', '2026-11-26 03:15:00.123456',
              '0000-00-00 00:00:00', '-12345678901234567890.0123456789', 3.14159,
              '{{\"a\": \"it''s;\"}}', '🎉 café ñ 漢字', 'ñandú', b'1010101010', 'b', 'x,y', 18446744073709551615, 21),
             (NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL, NULL)"
        ),
        "CREATE TABLE z_parent (id INT PRIMARY KEY, name VARCHAR(20)) ENGINE=InnoDB".to_owned(),
        "CREATE TABLE a_child (id INT PRIMARY KEY, parent_id INT,
            FOREIGN KEY (parent_id) REFERENCES z_parent(id)) ENGINE=InnoDB"
            .to_owned(),
        "INSERT INTO z_parent VALUES (1, 'uno'), (2, 'dos')".to_owned(),
        "INSERT INTO a_child VALUES (10, 1), (20, 2), (30, NULL)".to_owned(),
        "CREATE TABLE bulk (id INT PRIMARY KEY, payload VARCHAR(200)) ENGINE=InnoDB".to_owned(),
        "CREATE TABLE `we``ird;name` (`col ``x`` y` INT) ENGINE=InnoDB".to_owned(),
        "INSERT INTO `we``ird;name` VALUES (1), (NULL)".to_owned(),
        "CREATE VIEW v_summary AS SELECT id, emoji FROM hard WHERE id IS NOT NULL".to_owned(),
        "CREATE TRIGGER trg_hard_bi BEFORE INSERT ON hard FOR EACH ROW SET NEW.n_text = CONCAT(IFNULL(NEW.n_text, ''), '; trg')".to_owned(),
        "CREATE TRIGGER trg_bulk_bi BEFORE INSERT ON bulk FOR EACH ROW SET NEW.payload = UPPER(NEW.payload)".to_owned(),
        "CREATE PROCEDURE p_count(OUT n INT) BEGIN SELECT COUNT(*) INTO n FROM hard; END".to_owned(),
        "CREATE FUNCTION f_double(x INT) RETURNS INT DETERMINISTIC NO SQL RETURN x * 2".to_owned(),
    ];
    for s in stmts {
        c.query_drop(&s)
            .await
            .unwrap_or_else(|e| panic!("{e}\n{s}"));
    }
    for chunk in 0..4 {
        let values: Vec<String> = (0..1000)
            .map(|i| {
                let id = chunk * 1000 + i;
                format!("({id}, REPEAT('x{id};', 5))")
            })
            .collect();
        c.query_drop(format!("INSERT INTO bulk VALUES {}", values.join(",")))
            .await
            .unwrap();
    }
}

async fn checksums(
    c: &mut mysql_async::Conn,
    db: &str,
    tables: &[&str],
) -> Vec<(String, Option<u64>)> {
    let mut out = Vec::new();
    for t in tables {
        let ident = format!("`{db}`.`{}`", t.replace('`', "``"));
        let row: (String, Option<u64>) = c
            .query_first(format!("CHECKSUM TABLE {ident}"))
            .await
            .unwrap()
            .unwrap();
        out.push((t.to_string(), row.1));
    }
    out
}

async fn count(c: &mut mysql_async::Conn, sql: &str) -> u64 {
    c.query_first::<u64, _>(sql).await.unwrap().unwrap_or(0)
}

const TABLES: [&str; 5] = ["hard", "z_parent", "a_child", "bulk", "we`ird;name"];

async fn dump(info: &MySqlConnInfo) -> Vec<u8> {
    let mut sql = Vec::new();
    mysql_dump::dump(
        info,
        "src",
        &DumpOptions {
            batch_bytes: 8 * 1024,
            ..DumpOptions::default()
        },
        &mut sql,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    sql
}

async fn restore(
    info: &MySqlConnInfo,
    db: &str,
    mode: RestoreMode,
    tables: Option<Vec<String>>,
    sql: &[u8],
) -> Result<mysql_restore::RestoreStats, EngineError> {
    let progress = |_p: Progress| {};
    mysql_restore::restore(
        info,
        db,
        &RestoreOptions { mode, tables },
        sql,
        &progress,
        &CancellationToken::new(),
        &AtomicBool::new(false),
    )
    .await
}

async fn roundtrip(flavor: Flavor) {
    let (_container, info) = start(flavor).await;
    let mut c = admin(&info).await;
    create_schema(&mut c).await;
    let sql = dump(&info).await;

    // CreateNew into a database that does not exist.
    assert!(!mysql_restore::database_exists(&info, "dst").await.unwrap());
    let stats = restore(&info, "dst", RestoreMode::CreateNew, None, &sql)
        .await
        .unwrap();
    assert!(stats.statements > 20, "{stats:?}");
    assert_eq!(stats.bytes, sql.len() as u64);
    assert!(stats.tables.contains(&"bulk".to_owned()));
    assert!(mysql_restore::database_exists(&info, "dst").await.unwrap());
    let src = checksums(&mut c, "src", &TABLES).await;
    assert_eq!(
        src,
        checksums(&mut c, "dst", &TABLES).await,
        "{flavor:?}: CreateNew differs"
    );
    assert!(src.iter().all(|(_, s)| s.is_some()));
    // Triggers did not fire during the restore (the data is the dump's, not altered).
    assert_eq!(
        count(
            &mut c,
            "SELECT COUNT(*) FROM dst.hard WHERE n_text LIKE '%; trg'"
        )
        .await,
        0
    );
    assert_eq!(
        count(
            &mut c,
            "SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = 'dst'"
        )
        .await,
        2
    );
    assert_eq!(count(&mut c, "SELECT dst.f_double(21)").await, 42);
    assert_eq!(count(&mut c, "SELECT COUNT(*) FROM dst.v_summary").await, 2);
    let rows = mysql_restore::count_rows(
        &info,
        "dst",
        &["bulk".into(), "v_summary".into(), "nope".into()],
    )
    .await
    .unwrap();
    assert_eq!(
        rows,
        vec![("bulk".to_owned(), 4000)],
        "views and missing tables left out"
    );

    // A second CreateNew into the same database is refused (nothing is touched).
    let err = restore(&info, "dst", RestoreMode::CreateNew, None, &sql)
        .await
        .unwrap_err();
    assert!(matches!(err, EngineError::InvalidInput(_)), "{err:?}");
    // ReplaceExisting needs the database.
    let err = restore(&info, "nope", RestoreMode::ReplaceExisting, None, &sql)
        .await
        .unwrap_err();
    assert!(matches!(err, EngineError::NotFound(_)), "{err:?}");

    // ReplaceExisting over a modified database brings it back.
    c.query_drop("DELETE FROM dst.bulk WHERE id < 2000")
        .await
        .unwrap();
    c.query_drop("UPDATE dst.hard SET emoji = 'changed'")
        .await
        .unwrap();
    c.query_drop("DROP TRIGGER dst.trg_bulk_bi").await.unwrap();
    c.query_drop("CREATE TABLE dst.extra (id INT)")
        .await
        .unwrap();
    restore(&info, "dst", RestoreMode::ReplaceExisting, None, &sql)
        .await
        .unwrap();
    assert_eq!(
        src,
        checksums(&mut c, "dst", &TABLES).await,
        "{flavor:?}: Replace differs"
    );
    assert_eq!(
        count(
            &mut c,
            "SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = 'dst'"
        )
        .await,
        2
    );
    // Objects that are not in the dump stay (a restore does not drop the database).
    assert_eq!(
        count(&mut c, "SELECT COUNT(*) FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'dst' AND TABLE_NAME = 'extra'").await,
        1
    );

    // Only(tables): just `bulk` (and its trigger); `hard` keeps its local change.
    c.query_drop("DELETE FROM dst.bulk").await.unwrap();
    c.query_drop("UPDATE dst.hard SET emoji = 'local'")
        .await
        .unwrap();
    c.query_drop("DROP TRIGGER dst.trg_bulk_bi").await.unwrap();
    c.query_drop("DROP TRIGGER dst.trg_hard_bi").await.unwrap();
    let stats = restore(
        &info,
        "dst",
        RestoreMode::ReplaceExisting,
        Some(vec!["bulk".into()]),
        &sql,
    )
    .await
    .unwrap();
    assert_eq!(stats.tables, vec!["bulk".to_owned()]);
    assert_eq!(count(&mut c, "SELECT COUNT(*) FROM dst.bulk").await, 4000);
    assert_eq!(
        count(
            &mut c,
            "SELECT COUNT(*) FROM dst.hard WHERE emoji = 'local'"
        )
        .await,
        2,
        "other tables untouched"
    );
    let triggers: Vec<String> = c
        .query("SELECT TRIGGER_NAME FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = 'dst'")
        .await
        .unwrap();
    assert_eq!(triggers, vec!["trg_bulk_bi".to_owned()]);

    // Only(tables) into a new database: only those tables and views exist.
    restore(
        &info,
        "partial",
        RestoreMode::CreateNew,
        Some(vec!["z_parent".into(), "a_child".into()]),
        &sql,
    )
    .await
    .unwrap();
    let mut names: Vec<String> = c
        .query("SELECT TABLE_NAME FROM information_schema.TABLES WHERE TABLE_SCHEMA = 'partial'")
        .await
        .unwrap();
    names.sort();
    assert_eq!(names, vec!["a_child".to_owned(), "z_parent".to_owned()]);
    assert_eq!(
        checksums(&mut c, "partial", &["z_parent", "a_child"]).await,
        checksums(&mut c, "src", &["z_parent", "a_child"]).await
    );
    mysql_restore::drop_database(&info, "partial")
        .await
        .unwrap();
    assert!(
        !mysql_restore::database_exists(&info, "partial")
            .await
            .unwrap()
    );

    // A DEFINER that does not exist on the target is removed with a warning.
    let with_definer = b"DROP VIEW IF EXISTS `vd`;\nCREATE ALGORITHM=UNDEFINED DEFINER=`ghost`@`%` SQL SECURITY DEFINER VIEW `vd` AS select 1 AS `one`;\nDROP FUNCTION IF EXISTS `fd`;\nDELIMITER ;;\nCREATE DEFINER=`root`@`%` FUNCTION `fd`() RETURNS int DETERMINISTIC NO SQL RETURN 7 ;;\nDELIMITER ;\n";
    let stats = restore(
        &info,
        "dst",
        RestoreMode::ReplaceExisting,
        None,
        with_definer,
    )
    .await
    .unwrap();
    assert_eq!(stats.warnings.len(), 1, "{:?}", stats.warnings);
    assert!(stats.warnings[0].contains("ghost"));
    assert_eq!(count(&mut c, "SELECT one FROM dst.vd").await, 1);
    assert_eq!(
        count(&mut c, "SELECT dst.fd()").await,
        7,
        "an existing definer stays"
    );

    // Errors are classified and name the statement.
    let err = restore(
        &info,
        "dst",
        RestoreMode::ReplaceExisting,
        None,
        b"SELECT 1;\nINSERT INTO nope VALUES (1);",
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&err, EngineError::NotFound(m) if m.contains("INSERT INTO nope")),
        "{err:?}"
    );
    let err = restore(
        &info,
        "dst",
        RestoreMode::ReplaceExisting,
        None,
        b"THIS IS NOT SQL;",
    )
    .await
    .unwrap_err();
    assert!(matches!(err, EngineError::Protocol(_)), "{err:?}");

    // Cancellation between statements.
    let created = AtomicBool::new(false);
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let cancel_soon = move |p: Progress| {
        if p.items_done > 3 {
            token.cancel();
        }
    };
    let err = mysql_restore::restore(
        &info,
        "cancelled",
        &RestoreOptions {
            mode: RestoreMode::CreateNew,
            tables: None,
        },
        &sql[..],
        &cancel_soon,
        &cancel,
        &created,
    )
    .await;
    assert!(err.unwrap_err().is_cancelled());
    // The database it created is left for the caller (the pipeline drops it), and reported.
    assert!(created.load(Ordering::SeqCst));
    assert!(
        mysql_restore::database_exists(&info, "cancelled")
            .await
            .unwrap()
    );
    mysql_restore::drop_database(&info, "cancelled")
        .await
        .unwrap();
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4)"]
async fn mysql_84_restore_roundtrip() {
    roundtrip(Flavor::MySql84).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mariadb:11)"]
async fn mariadb_11_restore_roundtrip() {
    roundtrip(Flavor::MariaDb11).await;
}
