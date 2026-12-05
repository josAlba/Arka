//! Prueba de ida y vuelta del volcado nativo (SDD §18) contra MySQL 8.4 y
//! MariaDB 11 en Docker: crear un esquema con tipos difíciles → `dump` →
//! restaurar con el cliente `mysql`/`mariadb` del contenedor en otra BD →
//! comparar `CHECKSUM TABLE`.
//!
//! Requiere Docker. Ejecutar con `cargo test -p arka-engines -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use arka_engines::mysql_dump::{self, DumpOptions, MySqlConnInfo, TableKind, TlsMode};
use arka_engines::{CancellationToken, EngineError, NoProgress, Progress};
use mysql_async::prelude::Queryable;
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const ROOT_PW: &str = "rootpw-Arka1";
/// JSON con comillas, apóstrofo, escapes Unicode y emoji (literal SQL).
const JSON_LIT: &str =
    r#"'{"a": "it''s \\"q\\"", "n": [1, 2.5, null], "u": "\\u00e9", "e": "🎉"}'"#;

#[derive(Clone, Copy, Debug)]
enum Flavor {
    MySql84,
    MariaDb11,
}

impl Flavor {
    fn image(self) -> (&'static str, &'static str) {
        match self {
            Self::MySql84 => ("mysql", "8.4"),
            Self::MariaDb11 => ("mariadb", "11"),
        }
    }
    fn client(self) -> &'static str {
        match self {
            Self::MySql84 => "mysql",
            Self::MariaDb11 => "mariadb",
        }
    }
    fn password_env(self) -> &'static str {
        match self {
            Self::MySql84 => "MYSQL_ROOT_PASSWORD",
            Self::MariaDb11 => "MARIADB_ROOT_PASSWORD",
        }
    }
}

struct Server {
    container: ContainerAsync<GenericImage>,
    info: MySqlConnInfo,
}

async fn start(flavor: Flavor) -> Server {
    let (name, tag) = flavor.image();
    let container = GenericImage::new(name, tag)
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var(flavor.password_env(), ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start container");
    let port = container.get_host_port_ipv4(3306).await.unwrap();
    let mut info = MySqlConnInfo::new("127.0.0.1", port, "root", SecretString::from(ROOT_PW));
    info.tls = TlsMode::Preferred;

    // La imagen arranca primero un servidor temporal sin red; se espera al definitivo.
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        match mysql_dump::probe(&info).await {
            Ok(_) => break,
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => panic!("{flavor:?} never became ready: {e}"),
        }
    }
    Server { container, info }
}

async fn admin(info: &MySqlConnInfo, db: Option<&str>) -> mysql_async::Conn {
    let opts = mysql_async::OptsBuilder::default()
        .ip_or_hostname(info.host.clone())
        .tcp_port(info.port)
        .user(Some("root"))
        .pass(Some(ROOT_PW))
        .db_name(db)
        .prefer_socket(false);
    mysql_async::Conn::new(opts).await.unwrap()
}

/// Esquema con los tipos difíciles de §18.
async fn create_schema(info: &MySqlConnInfo, flavor: Flavor) {
    let mut c = admin(info, None).await;
    // En MariaDB, JSON es un alias de LONGTEXT + CHECK(JSON_VALID).
    let json_type = "JSON";
    let all_bytes: String = (0u8..=255).map(|b| format!("{b:02X}")).collect();
    let stmts = vec![
        "SET SESSION sql_mode = ''".to_owned(),
        "SET SESSION time_zone = '+00:00'".to_owned(),
        "CREATE DATABASE src CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci".to_owned(),
        "USE src".to_owned(),
        format!(
            "CREATE TABLE hard (
                id INT AUTO_INCREMENT PRIMARY KEY,
                b BLOB, vb VARBINARY(16), bin4 BINARY(4),
                n_int INT NULL, n_text TEXT NULL,
                dt DATETIME(6), d DATE, ts TIMESTAMP NULL DEFAULT NULL, t TIME,
                zero_dt DATETIME DEFAULT '0000-00-00 00:00:00', zero_d DATE,
                dec1 DECIMAL(30,10), f FLOAT, dbl DOUBLE,
                j {json_type} NULL,
                emoji VARCHAR(100) CHARACTER SET utf8mb4,
                latin VARCHAR(50) CHARACTER SET latin1,
                bits BIT(10), flag BIT(1),
                e ENUM('a','b','c'), s SET('x','y'),
                yr YEAR, big BIGINT UNSIGNED, small TINYINT,
                gen INT AS (n_int * 2) VIRTUAL,
                created DATETIME DEFAULT CURRENT_TIMESTAMP,
                KEY (n_int)
            ) ENGINE=InnoDB"
        ),
        // Hijo con FK hacia una tabla que se vuelca después (orden alfabético).
        "CREATE TABLE z_parent (id INT PRIMARY KEY, name VARCHAR(20)) ENGINE=InnoDB".to_owned(),
        "CREATE TABLE a_child (id INT PRIMARY KEY, parent_id INT,
            FOREIGN KEY (parent_id) REFERENCES z_parent(id)) ENGINE=InnoDB"
            .to_owned(),
        "CREATE TABLE bulk (id INT PRIMARY KEY, payload VARCHAR(200), blobby VARBINARY(64)) ENGINE=InnoDB"
            .to_owned(),
        "CREATE TABLE logs (id INT PRIMARY KEY, msg TEXT) ENGINE=InnoDB".to_owned(),
        "CREATE TABLE `we``ird name` (`col ``x`` y` INT) ENGINE=InnoDB".to_owned(),
        // Datos.
        format!(
            "INSERT INTO hard (b, vb, bin4, n_int, n_text, dt, d, ts, t, zero_dt, zero_d, dec1, f, dbl, j,
                emoji, latin, bits, flag, e, s, yr, big, small) VALUES
             (UNHEX('{all_bytes}'), 0x00FF00FF, 0x00000000, NULL, NULL,
              '2026-11-26 03:15:00.123456', '2024-02-29', '2026-01-01 00:00:01', '-838:59:59',
              '0000-00-00 00:00:00', '0000-00-00', '-12345678901234567890.0123456789', 3.14159, 2.718281828459045,
              {JSON_LIT},
              '🎉👩‍💻 café ñ 漢字', 'ñandú', b'1010101010', b'1', 'b', 'x,y', 2026, 18446744073709551615, -128)"
        ),
        "INSERT INTO hard (id) VALUES (100)".to_owned(),
        "INSERT INTO hard (n_int, n_text, emoji, b, dec1, zero_dt, bits, flag) VALUES
            (7, 'back\\\\slash \\'q\\' \"dq\" \\n nl \\r cr \\t tab \\0 nul \\Z ctrlz %_', '', '', 0.0000000001,
             '2026-00-00 00:00:00', b'0', b'0')"
            .to_owned(),
        "INSERT INTO z_parent VALUES (1, 'uno'), (2, 'dos')".to_owned(),
        "INSERT INTO a_child VALUES (10, 1), (20, 2), (30, NULL)".to_owned(),
        "INSERT INTO logs VALUES (1, 'secret log line')".to_owned(),
        "INSERT INTO `we``ird name` VALUES (1), (NULL)".to_owned(),
        // Vistas (una sobre otra) y trigger que alteraría los datos si se
        // ejecutase durante la restauración.
        "CREATE VIEW v_summary AS SELECT id, emoji, n_int FROM hard WHERE n_int IS NOT NULL".to_owned(),
        "CREATE VIEW a_top AS SELECT id FROM v_summary WHERE n_int > 0".to_owned(),
        "CREATE TRIGGER trg_hard_bi BEFORE INSERT ON hard FOR EACH ROW SET NEW.n_int = IFNULL(NEW.n_int, 0) + 1000"
            .to_owned(),
        "CREATE PROCEDURE p_count(OUT n INT) BEGIN SELECT COUNT(*) INTO n FROM hard; END".to_owned(),
        "CREATE FUNCTION f_double(x INT) RETURNS INT DETERMINISTIC NO SQL RETURN x * 2".to_owned(),
    ];
    for s in stmts {
        c.query_drop(&s)
            .await
            .unwrap_or_else(|e| panic!("{flavor:?}: {e}\n{s}"));
    }
    // ~6000 filas para forzar varios INSERT por lotes.
    for chunk in 0..6 {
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

async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) -> String {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let stdout = String::from_utf8_lossy(&res.stdout_to_vec().await.unwrap()).into_owned();
    let stderr = String::from_utf8_lossy(&res.stderr_to_vec().await.unwrap()).into_owned();
    let code = res.exit_code().await.unwrap();
    assert_eq!(
        code,
        Some(0),
        "command failed: {script}\nstdout: {stdout}\nstderr: {stderr}"
    );
    stdout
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

async fn roundtrip(flavor: Flavor) {
    let server = start(flavor).await;
    let info = &server.info;
    create_schema(info, flavor).await;

    // probe / list_databases / inspect / estimate
    let probe = mysql_dump::probe(info).await.unwrap();
    assert!(!probe.server_version.is_empty());
    match flavor {
        Flavor::MySql84 => assert!(probe.server_version.starts_with("8.4"), "{probe:?}"),
        Flavor::MariaDb11 => assert!(probe.server_version.contains("MariaDB"), "{probe:?}"),
    }
    let dbs = mysql_dump::list_databases(info).await.unwrap();
    let src = dbs.iter().find(|d| d.name == "src").expect("src listed");
    assert!(src.size_bytes > 0, "size of `src`: {src:?}");
    assert!(src.table_count > 0, "tables of `src`: {src:?}");
    assert!(dbs.iter().all(|d| d.name != "mysql"), "{dbs:?}");
    let catalog = mysql_dump::inspect(info, "src").await.unwrap();
    let kinds: Vec<(&str, TableKind)> = catalog
        .tables
        .iter()
        .map(|t| (t.name.as_str(), t.kind))
        .collect();
    assert!(kinds.contains(&("hard", TableKind::Table)));
    assert!(kinds.contains(&("v_summary", TableKind::View)));
    let opts = DumpOptions {
        exclude_data: vec!["logs".into()],
        // Routines, triggers and events are included by default.
        batch_bytes: 8 * 1024,
        ..DumpOptions::default()
    };
    let estimate = mysql_dump::estimate(info, "src", &opts).await.unwrap();
    assert!(estimate > 0);

    // Errores clasificados.
    let err = mysql_dump::inspect(info, "does_not_exist")
        .await
        .unwrap_err();
    assert!(
        matches!(
            err,
            EngineError::NotFound(_) | EngineError::PermissionDenied(_)
        ),
        "{err:?}"
    );
    let mut bad = info.clone();
    bad.password = SecretString::from("wrong");
    let err = mysql_dump::probe(&bad).await.unwrap_err();
    assert!(matches!(err, EngineError::Auth(_)), "{err:?}");
    assert!(err.is_permanent());

    // Volcado.
    let dir = tempfile::tempdir().unwrap();
    let sql_path = dir.path().join("src.sql");
    let mut file = tokio::fs::File::create(&sql_path).await.unwrap();
    let reports = AtomicU64::new(0);
    let progress = |_p: Progress| {
        reports.fetch_add(1, Ordering::Relaxed);
    };
    let stats = mysql_dump::dump(
        info,
        "src",
        &opts,
        &mut file,
        &progress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    drop(file);
    let sql = std::fs::read(&sql_path).unwrap();
    assert_eq!(stats.total_bytes, sql.len() as u64);
    assert!(reports.load(Ordering::Relaxed) > 5);
    let bulk = stats.per_table.iter().find(|t| t.name == "bulk").unwrap();
    assert_eq!(bulk.rows, 6000);
    let logs = stats.per_table.iter().find(|t| t.name == "logs").unwrap();
    assert_eq!(logs.rows, 0, "exclude_data");
    assert_eq!(stats.views, 2);
    assert_eq!(stats.triggers, 1);
    assert_eq!(stats.routines, 2);
    let text = String::from_utf8_lossy(&sql);
    if let Ok(path) = std::env::var("ARKA_KEEP_DUMP") {
        std::fs::write(format!("{path}.{flavor:?}.sql"), &sql).unwrap();
    }
    assert!(
        text.matches("INSERT INTO `bulk`").count() > 3,
        "batched inserts"
    );
    assert!(!text.contains("secret log line"));
    assert!(!text.contains("DEFINER="), "definers stripped");
    assert!(text.contains("START") || text.contains("Arka native MySQL dump"));
    // El volcado no debe atarse a la BD de origen.
    assert!(!text.contains("`src`."), "dump references source schema");

    // Restaurar en otra BD con el cliente del contenedor.
    let mut c = admin(info, None).await;
    c.query_drop("CREATE DATABASE dst CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci")
        .await
        .unwrap();
    let id = server.container.id().to_owned();
    let status = tokio::process::Command::new("docker")
        .args([
            "cp",
            sql_path.to_str().unwrap(),
            &format!("{id}:/tmp/dump.sql"),
        ])
        .status()
        .await
        .unwrap();
    assert!(status.success(), "docker cp failed");
    exec_ok(
        &server.container,
        &format!(
            "{} -uroot -p'{ROOT_PW}' dst < /tmp/dump.sql",
            flavor.client()
        ),
    )
    .await;

    // Comparación.
    let tables = ["hard", "z_parent", "a_child", "bulk", "we`ird name"];
    let src = checksums(&mut c, "src", &tables).await;
    let dst = checksums(&mut c, "dst", &tables).await;
    assert_eq!(src, dst, "{flavor:?}: CHECKSUM TABLE differs");
    for (t, sum) in &src {
        assert!(sum.is_some(), "{t} has no checksum");
    }
    // Comparación fila a fila de la tabla difícil (incluye columnas generadas).
    let diff: Option<u64> = c
        .query_first(
            "SELECT COUNT(*) FROM src.hard a LEFT JOIN dst.hard b ON a.id = b.id
             WHERE b.id IS NULL OR NOT (a.b <=> b.b AND a.vb <=> b.vb AND a.bin4 <=> b.bin4
               AND a.n_int <=> b.n_int AND a.n_text <=> b.n_text AND a.dt <=> b.dt AND a.d <=> b.d
               AND a.ts <=> b.ts AND a.t <=> b.t AND CAST(a.zero_dt AS CHAR) <=> CAST(b.zero_dt AS CHAR)
               AND CAST(a.zero_d AS CHAR) <=> CAST(b.zero_d AS CHAR) AND a.dec1 <=> b.dec1
               AND a.f <=> b.f AND a.dbl <=> b.dbl AND a.j <=> b.j AND a.emoji <=> b.emoji
               AND a.latin <=> b.latin AND a.bits <=> b.bits AND a.flag <=> b.flag AND a.e <=> b.e
               AND a.s <=> b.s AND a.yr <=> b.yr AND a.big <=> b.big AND a.small <=> b.small
               AND a.gen <=> b.gen AND a.created <=> b.created)",
        )
        .await
        .unwrap();
    assert_eq!(diff, Some(0), "{flavor:?}: rows differ");
    let zero: Option<String> = c
        .query_first("SELECT CAST(zero_dt AS CHAR) FROM dst.hard WHERE id = 1")
        .await
        .unwrap();
    assert_eq!(zero.as_deref(), Some("0000-00-00 00:00:00"));
    let logs_rows: Option<u64> = c
        .query_first("SELECT COUNT(*) FROM dst.logs")
        .await
        .unwrap();
    assert_eq!(logs_rows, Some(0), "logs restored without data");
    // Vistas, trigger y rutinas restaurados en dst.
    let top: Option<u64> = c
        .query_first("SELECT COUNT(*) FROM dst.a_top")
        .await
        .unwrap();
    let src_top: Option<u64> = c
        .query_first("SELECT COUNT(*) FROM src.a_top")
        .await
        .unwrap();
    assert_eq!(top, src_top);
    let trg: Option<u64> = c
        .query_first(
            "SELECT COUNT(*) FROM information_schema.TRIGGERS WHERE TRIGGER_SCHEMA = 'dst'",
        )
        .await
        .unwrap();
    assert_eq!(trg, Some(1));
    let f: Option<i64> = c.query_first("SELECT dst.f_double(21)").await.unwrap();
    assert_eq!(f, Some(42));

    // Cancelación a mitad de volcado.
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let cancel_on_first = move |p: Progress| {
        if p.bytes_done > 0 {
            token.cancel();
        }
    };
    let mut sink = tokio::io::sink();
    let err = mysql_dump::dump(
        info,
        "src",
        &DumpOptions {
            batch_bytes: 4096,
            cancel_check_rows: 10,
            ..DumpOptions::default()
        },
        &mut sink,
        &cancel_on_first,
        &cancel,
    )
    .await
    .unwrap_err();
    assert!(err.is_cancelled(), "{err:?}");
    // La conexión del volcado cancelado se ha matado: no queda ninguna
    // consulta del usuario root sobre `src` en curso.
    tokio::time::sleep(Duration::from_millis(500)).await;
    let busy: Option<u64> = c
        .query_first(
            "SELECT COUNT(*) FROM information_schema.PROCESSLIST
             WHERE DB = 'src' AND COMMAND = 'Query' AND ID <> CONNECTION_ID()",
        )
        .await
        .unwrap();
    assert_eq!(busy, Some(0));

    // Volcado solo-DDL.
    let mut ddl_only = Vec::new();
    let stats = mysql_dump::dump(
        info,
        "src",
        &DumpOptions {
            schema_only: true,
            include_triggers: false,
            include_views: false,
            ..DumpOptions::default()
        },
        &mut ddl_only,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    assert_eq!(stats.total_rows, 0);
    let ddl_text = String::from_utf8_lossy(&ddl_only);
    assert!(!ddl_text.contains("INSERT INTO"));
    assert!(ddl_text.contains("CREATE TABLE `bulk`"));
    assert!(!ddl_text.contains("CREATE TRIGGER"));

    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4)"]
async fn mysql_84_roundtrip() {
    roundtrip(Flavor::MySql84).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mariadb:11)"]
async fn mariadb_11_roundtrip() {
    roundtrip(Flavor::MariaDb11).await;
}

/// Edge cases found in review: FLOAT precision and views whose column aliases look like
/// references to other views.
async fn edge_cases(flavor: Flavor) {
    let server = start(flavor).await;
    let info = &server.info;
    let mut c = admin(info, None).await;
    for stmt in [
        "CREATE DATABASE edge CHARACTER SET utf8mb4",
        "USE edge",
        "CREATE TABLE fl (id INT PRIMARY KEY, f FLOAT, fu FLOAT(7,4))",
        "INSERT INTO fl VALUES (1, 1234567, 1.2345), (2, 0.1234567, 123.4567), \
         (3, -3.4028234e38, NULL), (4, 1.17549435e-38, 0), (5, 16777217, -0.0001)",
        "CREATE TABLE base (c INT)",
        "INSERT INTO base VALUES (1), (2)",
        // `d` has a column aliased `c`; `c` really depends on `d`.
        "CREATE VIEW d AS SELECT base.c AS c FROM base",
        "CREATE VIEW c AS SELECT d.c AS x FROM d",
    ] {
        c.query_drop(stmt).await.unwrap();
    }

    let dir = tempfile::tempdir().unwrap();
    let sql_path = dir.path().join("edge.sql");
    let mut file = tokio::fs::File::create(&sql_path).await.unwrap();
    mysql_dump::dump(
        info,
        "edge",
        &DumpOptions::default(),
        &mut file,
        &NoProgress,
        &CancellationToken::new(),
    )
    .await
    .unwrap();
    drop(file);

    c.query_drop("CREATE DATABASE edge_dst CHARACTER SET utf8mb4")
        .await
        .unwrap();
    let id = server.container.id().to_owned();
    let status = tokio::process::Command::new("docker")
        .args([
            "cp",
            sql_path.to_str().unwrap(),
            &format!("{id}:/tmp/edge.sql"),
        ])
        .status()
        .await
        .unwrap();
    assert!(status.success(), "docker cp failed");
    exec_ok(
        &server.container,
        &format!(
            "{} -uroot -p'{ROOT_PW}' edge_dst < /tmp/edge.sql",
            flavor.client()
        ),
    )
    .await;

    let diff: Option<u64> = c
        .query_first(
            "SELECT COUNT(*) FROM edge.fl a LEFT JOIN edge_dst.fl b ON a.id = b.id \
             WHERE b.id IS NULL OR NOT (a.f <=> b.f AND a.fu <=> b.fu)",
        )
        .await
        .unwrap();
    assert_eq!(diff, Some(0), "{flavor:?}: FLOAT values changed");
    let rows: Option<u64> = c
        .query_first("SELECT COUNT(*) FROM edge_dst.c")
        .await
        .unwrap();
    assert_eq!(rows, Some(2), "{flavor:?}: views restored");
    c.disconnect().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mysql:8.4)"]
async fn mysql_84_edge_cases() {
    edge_cases(Flavor::MySql84).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (mariadb:11)"]
async fn mariadb_11_edge_cases() {
    edge_cases(Flavor::MariaDb11).await;
}
