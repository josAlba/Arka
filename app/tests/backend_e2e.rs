//! Headless end-to-end test of the composition root: `Backend::start` with temporary folders
//! and an in-memory keychain, a MySQL 8.4 server and an SFTP server in Docker, two tasks with
//! `keep_last = 2`, three manual copies of each, a scheduled copy driven by an injected clock,
//! and every read model / UI event the screens rely on.
//!
//! Requires Docker: `cargo test -p arka-app --test backend_e2e -- --include-ignored`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::{
    READMODEL_INVALIDATED, REPOSITORY_STATUS, RUN_PROGRESS, RUN_STATE, RecordingEmitter, UiEvent,
};
use arka_app::logging::{RunLogLayer, run_log_targets};
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{
    AccessInput, RetentionInput, ScheduleInput, SourceInput, SshAuthInput,
};
use arka_application::commands::{
    CreatePlan, DuplicatePlan, RegisterServer, RunPlanNow, TestAccess, TrustHostKey,
};
use arka_application::dto::{
    AccessKindDto, ActivityCategory, FinishedOutcomeDto, LineState, LogLevelDto, ResourceNodeDto,
    RunStateDto, SourceKindDto, TriggerDto, VersionDto, VersionStatusDto,
};
use arka_application::ports::{ActivityPageRequest, PageRequest};
use arka_application::queries::{
    ActivityFilterInput, GetPlanDetail, GetRunDetail, GetSchematic, ListActivity, ListPlans,
    ListRunOutcomes, ListVersions, PreviewFileSelection, VersionFilterInput,
};
use arka_application::testing::FixedClock;
use arka_infrastructure::secrets::MemorySecretStore;
use arka_time::{SignedDuration, Timestamp};
use mysql_async::prelude::Queryable;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;

// --- Containers ----------------------------------------------------------------------------

const ROOT_PW: &str = "rootpw-Arka1";
const SFTP_USER: &str = "foo";
const SFTP_PASSWORD: &str = "pass-Arka1";
const SITE: &str = "/home/foo/upload/site";

async fn exec_ok(container: &ContainerAsync<GenericImage>, script: &str) {
    let mut res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    let stderr = String::from_utf8_lossy(&res.stderr_to_vec().await.unwrap()).into_owned();
    assert_eq!(
        res.exit_code().await.unwrap(),
        Some(0),
        "{script}\n{stderr}"
    );
}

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
        "CREATE TABLE shop.customers (id INT PRIMARY KEY, name VARCHAR(100))",
        "CREATE TABLE shop.orders (id INT PRIMARY KEY, customer INT, total DECIMAL(12,2))",
        // Big enough for the progress sampler (100 ms) to see the copy.
        "CREATE TABLE shop.audit_log (id INT PRIMARY KEY, line VARCHAR(200))",
        "SET SESSION cte_max_recursion_depth = 200000",
        "INSERT INTO shop.audit_log WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 \
         FROM n WHERE i < 150000) SELECT i, REPEAT(MD5(i), 4) FROM n",
        "INSERT INTO shop.customers SELECT id, CONCAT('Cliente ', id) FROM shop.audit_log \
         WHERE id <= 500",
        "INSERT INTO shop.orders SELECT id, id, id * 1.25 FROM shop.customers",
    ] {
        c.query_drop(stmt).await.unwrap();
    }
    c.disconnect().await.unwrap();
    (container, port)
}

async fn start_sftp() -> (ContainerAsync<GenericImage>, u16) {
    let container = GenericImage::new("atmoz/sftp", "latest")
        .with_exposed_port(22.tcp())
        .with_wait_for(WaitFor::message_on_stderr("Server listening on"))
        .with_cmd([format!("{SFTP_USER}:{SFTP_PASSWORD}:1001:100:upload")])
        .with_startup_timeout(Duration::from_secs(120))
        .start()
        .await
        .expect("start atmoz/sftp");
    let port = container.get_host_port_ipv4(22).await.unwrap();
    exec_ok(
        &container,
        &format!(
            "set -e; R={SITE}; mkdir -p $R/src $R/img; \
             printf '<?php echo 1;' > $R/index.php; printf '<?php echo 2;' > $R/src/a.php; \
             printf 'body{{}}' > $R/style.css; \
             dd if=/dev/urandom of=$R/img/big.png bs=1024 count=8192 2>/dev/null; \
             chown -R 1001:100 /home/foo/upload"
        ),
    )
    .await;
    (container, port)
}

// --- Helpers -------------------------------------------------------------------------------

/// Polls `check` until it returns `Some`, or fails after `secs`.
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
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// `RunPlanNow`, then waits until the run is terminal; returns its final state.
async fn run_now(backend: &Backend, plan_id: &str) -> RunStateDto {
    let run_id = backend
        .dispatch(RunPlanNow {
            plan_id: plan_id.to_owned(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    let state = eventually("the run to finish", 240, || async {
        let detail = backend
            .ask(GetRunDetail {
                run_id: run_id.clone(),
            })
            .await
            .unwrap();
        matches!(
            detail.state,
            RunStateDto::Succeeded | RunStateDto::Failed | RunStateDto::Cancelled
        )
        .then(|| (detail.state, detail.error))
    })
    .await;
    assert_eq!(state.0, RunStateDto::Succeeded, "{:?}", state.1);
    // The executor forgets the run right after the pipeline returns.
    eventually("the executor to be idle", 30, || async {
        backend.executor().active_runs().is_empty().then_some(())
    })
    .await;
    state.0
}

async fn resource(backend: &Backend, plan_id: &str) -> ResourceNodeDto {
    backend
        .ask(GetSchematic)
        .await
        .unwrap()
        .resources
        .into_iter()
        .find(|r| r.id == plan_id)
        .expect("resource in the schematic")
}

async fn versions_of(backend: &Backend, plan_id: &str) -> Vec<VersionDto> {
    backend
        .ask(ListVersions {
            filter: VersionFilterInput {
                plan_id: Some(plan_id.to_owned()),
                ..VersionFilterInput::default()
            },
            page: PageRequest::first(100),
        })
        .await
        .unwrap()
        .items
}

fn zips_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".zip"))
        .collect();
    names.sort();
    names
}

fn keep_last(n: u32) -> RetentionInput {
    RetentionInput {
        keep_last: Some(n),
        ..RetentionInput::default()
    }
}

// --- The test ------------------------------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker"]
#[allow(clippy::too_many_lines)]
async fn backend_end_to_end_with_mysql_and_sftp() {
    let ((_mysql, mysql_port), (_sftp, sftp_port)) = tokio::join!(start_mysql(), start_sftp());

    let dir = tempfile::tempdir().unwrap();
    // The run logs, as the app writes them.
    let subscriber = tracing_subscriber::registry()
        .with(RunLogLayer::new(&dir.path().join("runs")).with_filter(run_log_targets()));
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let emitter = Arc::new(RecordingEmitter::new());
    let clock = Arc::new(FixedClock::at(Timestamp::now()));
    let mut config = BackendConfig::in_dir(
        dir.path(),
        Arc::new(MemorySecretStore::new()),
        emitter.clone(),
    );
    config.clock = Some(clock.clone());
    let backend = Backend::start(config).await.unwrap();

    // --- Servers ---------------------------------------------------------------------------
    let db_server = backend
        .dispatch(RegisterServer {
            name: "db-01".into(),
            host: "127.0.0.1".into(),
            tags: vec![],
            group_id: None,
            accesses: vec![AccessInput::Mysql {
                login_from: None,
                port: Some(mysql_port),
                user: "root".into(),
                password: Some(ROOT_PW.into()),
                tls: None,
                tunnel: None,
            }],
        })
        .await
        .unwrap()
        .to_string();
    let tested = backend
        .dispatch(TestAccess {
            server_id: db_server.clone(),
            kind: AccessKindDto::Mysql,
        })
        .await
        .unwrap();
    assert!(tested.server_version.unwrap().starts_with("8.4"));

    let web_server = backend
        .dispatch(RegisterServer {
            name: "web-01".into(),
            host: "127.0.0.1".into(),
            tags: vec!["web".into()],
            group_id: None,
            accesses: vec![AccessInput::Sftp {
                port: Some(sftp_port),
                user: SFTP_USER.into(),
                auth: SshAuthInput::Password {
                    password: Some(SFTP_PASSWORD.into()),
                },
                jump: None,
            }],
        })
        .await
        .unwrap()
        .to_string();
    let tested = backend
        .dispatch(TestAccess {
            server_id: web_server.clone(),
            kind: AccessKindDto::Sftp,
        })
        .await
        .unwrap();
    assert!(!tested.host_key_trusted);
    backend
        .dispatch(TrustHostKey {
            server_id: web_server.clone(),
            fingerprint: tested.host_key.expect("host key presented"),
            kind: None,
            jump: false,
        })
        .await
        .unwrap();

    // --- Tasks -----------------------------------------------------------------------------
    let db_plan = backend
        .dispatch(CreatePlan {
            server_id: db_server.clone(),
            name: "shop".into(),
            source: SourceInput::Database {
                access: AccessKindDto::Mysql,
                database: "shop".into(),
                tables: None,
                exclude_data: vec![],
                container: None,
                file: None,
            },
            schedule: ScheduleInput::Manual,
            misfire: None,
            retention: keep_last(2),
            options: None,
            enabled: None,
        })
        .await
        .unwrap()
        .to_string();
    let files_plan = backend
        .dispatch(CreatePlan {
            server_id: web_server.clone(),
            name: "site".into(),
            source: SourceInput::Files {
                access: AccessKindDto::Sftp,
                root: "/upload/site".into(),
                include: vec![],
                exclude: vec![],
                follow_symlinks: false,
                preserve_metadata: true,
                volume: None,
                respect_arkaignore: true,
                respect_gitignore: false,
                docker_volume: None,
            },
            schedule: ScheduleInput::Manual,
            misfire: None,
            retention: keep_last(2),
            options: None,
            enabled: None,
        })
        .await
        .unwrap()
        .to_string();

    // --- Three copies of each --------------------------------------------------------------
    for _ in 0..3 {
        clock.advance(SignedDuration::from_hours(1));
        run_now(&backend, &db_plan).await;
        run_now(&backend, &files_plan).await;
    }

    // --- Schematic -------------------------------------------------------------------------
    for (plan, kind) in [
        (&db_plan, SourceKindDto::Database),
        (&files_plan, SourceKindDto::Files),
    ] {
        let r = eventually("the schematic to settle", 30, || async {
            let r = resource(&backend, plan).await;
            (r.versions_kept == 2 && r.line_state == LineState::Healthy && r.last_run.is_some())
                .then_some(r)
        })
        .await;
        assert_eq!(r.kind, kind);
        assert!(r.stored_bytes > 0);
        assert_eq!(r.active_run_id, None);
        let detail = backend
            .ask(GetPlanDetail {
                plan_id: plan.clone(),
            })
            .await
            .unwrap();
        assert!(!detail.breakdown.is_empty(), "breakdown of {kind:?}");
        assert_eq!(detail.versions.len(), 3, "timeline with the deleted one");
        if kind == SourceKindDto::Database {
            assert!(
                r.engine_version.as_deref().unwrap().starts_with("8.4"),
                "{:?}",
                r.engine_version
            );
            assert_eq!(
                detail.breakdown[0].label, "audit_log",
                "biggest table first"
            );
            assert_eq!(detail.breakdown[0].items, Some(150_000));
        } else {
            assert_eq!(r.engine_version, None);
            assert_eq!(detail.breakdown[0].label, "PNG");
            let php = detail.breakdown.iter().find(|b| b.label == "PHP").unwrap();
            assert_eq!(php.items, Some(2));
        }
    }

    // --- Registry of copies and files on disk ----------------------------------------------
    let root = dir.path().join("ArkaBackups");
    for plan in [&db_plan, &files_plan] {
        let versions = versions_of(&backend, plan).await;
        assert_eq!(versions.len(), 3, "deleted versions stay in the registry");
        let deleted: Vec<_> = versions
            .iter()
            .filter(|v| v.status == VersionStatusDto::Deleted)
            .collect();
        assert_eq!(deleted.len(), 1);
        assert_eq!(
            deleted[0].deleted_reason.as_deref(),
            Some("retention:keep_rules")
        );
        assert_eq!(deleted[0].id, versions[2].id, "the oldest one");
        for v in &versions {
            assert!(!v.run_id.is_empty());
            assert_eq!(v.trigger, TriggerDto::Manual);
            let on_disk = Path::new(&v.absolute_path).exists();
            assert_eq!(
                on_disk,
                v.status == VersionStatusDto::Available,
                "{}",
                v.file
            );
            assert!(v.absolute_path.starts_with(root.to_str().unwrap()));
        }
        let folder = Path::new(&versions[0].absolute_path).parent().unwrap();
        assert_eq!(zips_in(folder).len(), 2, "two zips kept on disk");
    }
    let staging = dir.path().join("staging");
    assert!(
        std::fs::read_dir(&staging).map_or(true, |mut d| d.next().is_none()),
        "staging cleaned"
    );

    // --- Activity --------------------------------------------------------------------------
    let activity = backend
        .ask(ListActivity {
            filter: ActivityFilterInput::default(),
            page: ActivityPageRequest::first(500),
        })
        .await
        .unwrap()
        .items;
    let messages: Vec<&str> = activity.iter().map(|a| a.message.as_str()).collect();
    assert!(
        messages
            .iter()
            .any(|m| m.starts_with("Arka ") && m.ends_with("iniciada"))
    );
    assert!(
        messages
            .iter()
            .filter(|m| m.starts_with("Nueva versión"))
            .count()
            >= 6,
        "{messages:#?}"
    );
    assert!(
        activity
            .iter()
            .filter(|a| a.category == ActivityCategory::Retention)
            .any(|a| a.message.starts_with("Eliminada")),
        "{messages:#?}"
    );

    // --- Run detail: version file and run log ----------------------------------------------
    let newest = &versions_of(&backend, &db_plan).await[0];
    let detail = backend
        .ask(GetRunDetail {
            run_id: newest.run_id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(detail.version_file.as_deref(), Some(newest.file.as_str()));
    assert!(
        detail
            .log_path
            .ends_with(&format!("runs/{}.log", newest.run_id))
    );
    assert!(
        detail
            .log
            .iter()
            .any(|l| l.message.starts_with("Extracción: completada")),
        "{:#?}",
        detail.log
    );
    assert!(detail.log.iter().all(|l| l.level != LogLevelDto::Error));

    // --- Heatmap, duplicate and file selection ---------------------------------------------
    let outcomes = backend
        .ask(ListRunOutcomes {
            from: arka_time::format_rfc3339(Timestamp::now() - SignedDuration::from_hours(24)),
            server_ids: vec![],
            plan_ids: vec![],
        })
        .await
        .unwrap();
    assert_eq!(outcomes.len(), 6);
    assert!(
        outcomes
            .iter()
            .all(|o| o.outcome == FinishedOutcomeDto::Succeeded)
    );
    let copy = backend
        .dispatch(DuplicatePlan {
            plan_id: files_plan.clone(),
        })
        .await
        .unwrap()
        .to_string();
    let copy = eventually("the copy in the task list", 30, || async {
        let plans = backend.ask(ListPlans::default()).await.unwrap();
        plans.into_iter().find(|p| p.id == copy)
    })
    .await;
    assert_eq!(copy.name, "site (copia)");
    assert!(!copy.enabled);
    let preview = backend
        .ask(PreviewFileSelection {
            server_id: web_server.clone(),
            access: AccessKindDto::Sftp,
            root: "/upload/site".into(),
            include: vec!["**/*.php".into()],
            exclude: vec![],
            follow_symlinks: false,
            respect_arkaignore: true,
            respect_gitignore: false,
        })
        .await
        .unwrap();
    assert_eq!((preview.files, preview.total_files), (2, 4));
    assert!(preview.total_bytes > 8 * 1024 * 1024);

    // --- UI events -------------------------------------------------------------------------
    assert!(emitter.count(RUN_PROGRESS) > 0, "run://progress");
    assert!(emitter.count(READMODEL_INVALIDATED) > 0);
    assert!(emitter.count(REPOSITORY_STATUS) > 0);
    let states: Vec<_> = emitter
        .events()
        .into_iter()
        .filter_map(|e| match e {
            UiEvent::RunState(s) => Some(s),
            _ => None,
        })
        .collect();
    assert!(emitter.count(RUN_STATE) >= 6);
    assert_eq!(
        states
            .iter()
            .filter(|s| s.state == RunStateDto::Succeeded)
            .count(),
        6
    );
    assert!(states.iter().any(|s| s.phase.is_some()), "phase changes");
    let progressed = emitter.events().into_iter().any(|e| match e {
        UiEvent::RunProgress(sample) => sample.iter().any(|p| p.plan_id == db_plan),
        _ => false,
    });
    assert!(progressed, "progress of the database copy");

    // --- A scheduled task (interval of 5 min, the minimum, on the injected clock) ----------
    let scheduled = backend
        .dispatch(CreatePlan {
            server_id: db_server.clone(),
            name: "shop cada 5 min".into(),
            source: SourceInput::Database {
                access: AccessKindDto::Mysql,
                database: "shop".into(),
                tables: Some(vec!["customers".into()]),
                exclude_data: vec![],
                container: None,
                file: None,
            },
            schedule: ScheduleInput::Interval { every_secs: 300 },
            misfire: None,
            retention: keep_last(5),
            options: None,
            enabled: None,
        })
        .await
        .unwrap()
        .to_string();
    // The scheduler loads the new plan on its next tick (1 s) with "now" as its last fire.
    eventually("the scheduler to track the plan", 30, || async {
        let id = scheduled.parse().unwrap();
        backend.scheduler().last_fire(id).await.map(|_| ())
    })
    .await;
    assert!(versions_of(&backend, &scheduled).await.is_empty());
    clock.advance(SignedDuration::from_secs(301));
    let version = eventually("the scheduled copy", 120, || async {
        versions_of(&backend, &scheduled).await.into_iter().next()
    })
    .await;
    assert_eq!(version.trigger, TriggerDto::Scheduled);
    eventually("the executor to be idle", 60, || async {
        backend.executor().active_runs().is_empty().then_some(())
    })
    .await;

    assert!(backend.shutdown().await, "every run finished in time");
}
