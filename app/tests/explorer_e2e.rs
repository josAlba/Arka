//! The data explorer of a dump (SDD §14.13) through the headless backend, on the multi-thread
//! runtime: a MySQL 8.4 server in Docker, a real backup of it, then the explorer **while
//! other backups run** (a database and a big local folder): preview from the index, the
//! conversion with `explorer://progress`, the sheet, the SQL (and its refusal to write), the
//! export, closing (the temporary database goes) and the clean-up at shutdown.
//!
//! Requires Docker: `cargo test -p arka-app --test explorer_e2e -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::{RecordingEmitter, UiEvent};
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{AccessInput, RetentionInput, ScheduleInput, SourceInput};
use arka_application::commands::{
    CloseDataExplorer, CreatePlan, OpenDataExplorer, RegisterServer, RunPlanNow,
};
use arka_application::dto::{
    AccessKindDto, ColumnKindDto, DbEngine, ExplorerCellDto, ExplorerQueryStatusDto,
    ExplorerStateDto, ExportFormatDto, RunStateDto,
};
use arka_application::ports::PageRequest;
use arka_application::queries::{
    BrowseExplorerTable, ExplorerFilterInput, ExplorerFilterOp, ExplorerSortInput,
    ExportExplorerResult, GetDataExplorer, GetRunDetail, ListVersions, PreviewDataExplorer,
    RunExplorerQuery, VersionFilterInput,
};
use arka_infrastructure::secrets::MemorySecretStore;
use mysql_async::prelude::Queryable;
use testcontainers::core::{IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

const ROOT_PW: &str = "rootpw-Arka1";

async fn start_mysql() -> (ContainerAsync<GenericImage>, u16) {
    let container = GenericImage::new("mysql", "8.4")
        .with_exposed_port(3306.tcp())
        .with_wait_for(WaitFor::Nothing)
        .with_env_var("MYSQL_ROOT_PASSWORD", ROOT_PW)
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start mysql");
    let port = container.get_host_port_ipv4(3306).await.unwrap();
    let opts = || {
        mysql_async::OptsBuilder::default()
            .ip_or_hostname("127.0.0.1")
            .tcp_port(port)
            .user(Some("root"))
            .pass(Some(ROOT_PW))
            .prefer_socket(false)
    };
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut c = loop {
        match mysql_async::Conn::new(opts()).await {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
            Err(e) => panic!("mysql never became ready: {e}"),
        }
    };
    for stmt in [
        "CREATE DATABASE shop",
        "CREATE TABLE shop.customers (id BIGINT UNSIGNED PRIMARY KEY, name VARCHAR(100), \
         city VARCHAR(40), KEY idx_city (city))",
        "CREATE TABLE shop.orders (id INT PRIMARY KEY, customer BIGINT UNSIGNED, total DECIMAL(12,2), \
         meta JSON)",
        "SET SESSION cte_max_recursion_depth = 200000",
        "INSERT INTO shop.customers WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 \
         FROM n WHERE i < 20000) SELECT i, CONCAT('Cliente ', i), ELT(1 + i % 3, 'Madrid', 'Lugo', 'Cádiz') FROM n",
        "INSERT INTO shop.orders SELECT id, id, id * 1.25, JSON_OBJECT('n', id) FROM shop.customers",
        "CREATE VIEW shop.v_madrid AS SELECT id, name FROM shop.customers WHERE city = 'Madrid'",
    ] {
        c.query_drop(stmt).await.unwrap();
    }
    c.disconnect().await.unwrap();
    (container, port)
}

async fn eventually<T, F, Fut>(what: &str, secs: u64, mut check: F) -> T
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Option<T>>,
{
    let deadline = Instant::now() + Duration::from_secs(secs);
    loop {
        if let Some(value) = check().await {
            return value;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn start_run(backend: &Backend, plan_id: &str) -> String {
    backend
        .dispatch(RunPlanNow {
            plan_id: plan_id.to_owned(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string()
}

async fn finish(backend: &Backend, run_id: &str) {
    let state = eventually("the run to finish", 300, || async {
        let d = backend
            .ask(GetRunDetail {
                run_id: run_id.to_owned(),
            })
            .await
            .unwrap();
        matches!(
            d.state,
            RunStateDto::Succeeded | RunStateDto::Failed | RunStateDto::Cancelled
        )
        .then_some((d.state, d.error))
    })
    .await;
    assert_eq!(state.0, RunStateDto::Succeeded, "{:?}", state.1);
}

fn files_in(dir: &Path) -> usize {
    std::fs::read_dir(dir).map_or(0, |d| d.count())
}

fn text(cell: &ExplorerCellDto) -> &str {
    match cell {
        ExplorerCellDto::Text { value, .. } | ExplorerCellDto::Integer { value } => value,
        other => panic!("text expected: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker"]
#[allow(clippy::too_many_lines)]
async fn explore_a_dump_while_backups_run() {
    let (_mysql, port) = start_mysql().await;
    let dir = tempfile::tempdir().unwrap();
    // A folder big enough for its copy to run while the explorer converts.
    let site = dir.path().join("site");
    std::fs::create_dir_all(&site).unwrap();
    for i in 0..24 {
        let bytes: Vec<u8> = (0..4_000_000u32)
            .map(|x| (x.wrapping_mul(2_654_435_761).wrapping_add(i) >> 13) as u8)
            .collect();
        std::fs::write(site.join(format!("blob-{i}.bin")), bytes).unwrap();
    }
    let emitter = Arc::new(RecordingEmitter::new());
    let backend = Backend::start(BackendConfig::in_dir(
        dir.path(),
        Arc::new(MemorySecretStore::new()),
        emitter.clone(),
    ))
    .await
    .unwrap();
    let explore_dir = dir.path().join("staging").join("explore");

    let server = backend
        .dispatch(RegisterServer {
            name: "db-01".into(),
            host: "127.0.0.1".into(),
            tags: vec![],
            group_id: None,
            accesses: vec![
                AccessInput::Mysql {
                    login_from: None,
                    port: Some(port),
                    user: "root".into(),
                    password: Some(ROOT_PW.into()),
                    tls: None,
                    tunnel: None,
                },
                AccessInput::Local { folder: None },
            ],
        })
        .await
        .unwrap()
        .to_string();
    let plan = |name: &str, source: SourceInput| CreatePlan {
        server_id: server.clone(),
        name: name.into(),
        source,
        schedule: ScheduleInput::Manual,
        misfire: None,
        retention: RetentionInput {
            keep_last: Some(5),
            ..RetentionInput::default()
        },
        options: None,
        enabled: None,
    };
    let db_plan = backend
        .dispatch(plan(
            "shop",
            SourceInput::Database {
                access: AccessKindDto::Mysql,
                database: "shop".into(),
                tables: None,
                exclude_data: vec![],
                container: None,
                file: None,
            },
        ))
        .await
        .unwrap()
        .to_string();
    let files_plan = backend
        .dispatch(plan(
            "site",
            SourceInput::Files {
                access: AccessKindDto::Local,
                root: site.to_string_lossy().into_owned(),
                include: vec![],
                exclude: vec![],
                follow_symlinks: false,
                preserve_metadata: false,
                volume: None,
                respect_arkaignore: true,
                respect_gitignore: false,
                docker_volume: None,
            },
        ))
        .await
        .unwrap()
        .to_string();
    let first = start_run(&backend, &db_plan).await;
    finish(&backend, &first).await;
    let version = eventually("the version", 30, || async {
        backend
            .ask(ListVersions {
                filter: VersionFilterInput {
                    plan_id: Some(db_plan.clone()),
                    ..VersionFilterInput::default()
                },
                page: PageRequest::first(10),
            })
            .await
            .unwrap()
            .items
            .into_iter()
            .next()
    })
    .await;

    // --- The dialog: tables, rows and sizes from the index -----------------------------------
    let preview = backend
        .ask(PreviewDataExplorer {
            version_id: version.id.clone(),
        })
        .await
        .unwrap();
    assert!(preview.supported, "{:?}", preview.unsupported_reason);
    assert!(preview.has_index);
    assert_eq!(preview.version.engine, DbEngine::Mysql);
    assert_eq!(preview.version.database.as_deref(), Some("shop"));
    let names: Vec<_> = preview.tables.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["customers", "orders"]);
    assert_eq!(preview.tables[0].rows, Some(20_000));
    assert!(preview.estimated_bytes > 0);
    assert_eq!(preview.views, 1);
    assert!(preview.free_bytes.unwrap() > preview.estimated_bytes);

    // --- Open it while two backups run --------------------------------------------------------
    let busy_files = start_run(&backend, &files_plan).await;
    let busy_db = start_run(&backend, &db_plan).await;
    let id = backend
        .dispatch(OpenDataExplorer {
            version_id: version.id.clone(),
            tables: None,
            sample_rows: None,
            create_indexes: true,
        })
        .await
        .unwrap();
    let session = eventually("the explorer to be ready", 120, || async {
        let s = backend
            .ask(GetDataExplorer {
                explorer_id: id.clone(),
            })
            .await
            .unwrap();
        assert_ne!(s.state, ExplorerStateDto::Failed, "{:?}", s.error);
        (s.state == ExplorerStateDto::Ready).then_some(s)
    })
    .await;
    // The backups were running at the same time.
    assert!(
        !backend.executor().active_runs().is_empty(),
        "the copies should still be running while the explorer converts"
    );
    finish(&backend, &busy_files).await;
    finish(&backend, &busy_db).await;
    assert_eq!(files_in(&explore_dir), 1);
    assert_eq!(
        backend
            .ask(PreviewDataExplorer {
                version_id: version.id.clone(),
            })
            .await
            .unwrap()
            .open_explorer_id
            .as_deref(),
        Some(id.as_str())
    );
    let customers = &session.tables[0];
    assert_eq!(customers.rows, 20_000);
    assert_eq!(customers.primary_key, ["id"]);
    assert_eq!(customers.columns[0].sqlite_type, "");
    assert!(customers.indexes.iter().all(|i| i.created));
    assert_eq!(session.tables[1].columns[2].kind, ColumnKindDto::Decimal);
    assert_eq!(session.tables[1].columns[3].kind, ColumnKindDto::Json);
    assert!(
        session
            .objects
            .iter()
            .any(|o| o.kind == "view" && o.name == "v_madrid")
    );
    assert!(session.db_bytes.unwrap() > 0);
    let progress: Vec<_> = emitter
        .events()
        .into_iter()
        .filter_map(|e| match e {
            UiEvent::ExplorerProgress(p) => Some(p),
            _ => None,
        })
        .flatten()
        .filter(|p| p.explorer_id == id)
        .collect();
    assert!(progress.iter().any(|p| p.state == ExplorerStateDto::Ready));

    // --- The sheet ------------------------------------------------------------------------------
    let page = backend
        .ask(BrowseExplorerTable {
            explorer_id: id.clone(),
            table: "orders".into(),
            sort: vec![ExplorerSortInput {
                column: "total".into(),
                desc: true,
            }],
            filters: vec![ExplorerFilterInput {
                column: "total".into(),
                op: ExplorerFilterOp::Lt,
                value: Some("100".into()),
            }],
            offset: 0,
            limit: 5,
        })
        .await
        .unwrap();
    assert_eq!(page.total, 79);
    assert_eq!(text(&page.rows[0].cells[2]), "98.75");
    assert!(page.rows[0].rowid.is_some());

    // --- SQL: reads, refuses to write --------------------------------------------------------
    let ok = backend
        .ask(RunExplorerQuery {
            explorer_id: id.clone(),
            query_id: "q1".into(),
            sql: "SELECT city, count(*) AS n FROM customers GROUP BY city ORDER BY city".into(),
            max_rows: None,
        })
        .await
        .unwrap();
    assert_eq!(ok.status, ExplorerQueryStatusDto::Ok);
    assert_eq!(ok.rows.len(), 3);
    assert_eq!(text(&ok.rows[0].cells[0]), "Cádiz");
    let refused = backend
        .ask(RunExplorerQuery {
            explorer_id: id.clone(),
            query_id: "q2".into(),
            sql: "DELETE FROM customers".into(),
            max_rows: None,
        })
        .await
        .unwrap();
    assert_eq!(refused.status, ExplorerQueryStatusDto::ReadOnly);
    let csv = backend
        .ask(ExportExplorerResult {
            explorer_id: id.clone(),
            query_id: "q3".into(),
            sql: "SELECT id, name FROM customers WHERE id <= 2 ORDER BY id".into(),
            format: ExportFormatDto::Csv,
        })
        .await
        .unwrap();
    assert_eq!(csv.content, "id,name\r\n1,Cliente 1\r\n2,Cliente 2\r\n");
    assert_eq!(csv.file_name, "shop-consulta.csv");

    // --- Closing deletes the temporary database ----------------------------------------------
    backend
        .dispatch(CloseDataExplorer {
            explorer_id: id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(files_in(&explore_dir), 0);
    assert!(
        backend
            .ask(GetDataExplorer {
                explorer_id: id.clone()
            })
            .await
            .is_err()
    );

    // --- A sample, cancelled; and the shutdown clean-up -----------------------------------
    let sampled = backend
        .dispatch(OpenDataExplorer {
            version_id: version.id.clone(),
            tables: Some(vec!["customers".into()]),
            sample_rows: Some(100),
            create_indexes: false,
        })
        .await
        .unwrap();
    let s = eventually("the sample", 60, || async {
        let s = backend
            .ask(GetDataExplorer {
                explorer_id: sampled.clone(),
            })
            .await
            .unwrap();
        (s.state == ExplorerStateDto::Ready).then_some(s)
    })
    .await;
    assert_eq!(s.tables.len(), 1);
    assert_eq!(s.tables[0].rows, 100);
    assert!(s.tables[0].sampled);
    assert_eq!(files_in(&explore_dir), 1);
    backend.shutdown().await;
    assert_eq!(files_in(&explore_dir), 0);
}
