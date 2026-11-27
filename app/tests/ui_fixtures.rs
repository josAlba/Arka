//! Real IPC responses for the UI mappers (`ui/src/lib/tauri/__fixtures__/responses.json`).
//!
//! Starts the headless backend in a temporary folder (in-memory keychain, no Docker), registers
//! a Local server, creates a files task over a temporary folder, runs it twice and serializes
//! the answer of every query the UI asks, a few `IpcError`s and the last payload of every UI
//! event — exactly what the webview receives. The inputs are built from the JSON the UI sends,
//! so the test also checks that the UI input shapes deserialize.
//!
//! - `cargo test -p arka-app --test ui_fixtures`: runs the flow and checks the fixture exists.
//! - `ARKA_UPDATE_FIXTURES=1 cargo test -p arka-app --test ui_fixtures`: rewrites it.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::{RecordingEmitter, UiEvent};
use arka_app::ipc::{AppInfoDto, DiagnosticsDto, IpcError};
use arka_app::logging::{RunLogLayer, run_log_targets};
use arka_app::{Backend, BackendConfig};
use arka_application::AppError;
use arka_application::commands::{
    CreatePlan, CreateServerGroup, PinVersion, RegisterServer, RemoveServer, RunPlanNow,
    SetServerAppearance, TestAccess, UpdatePlan,
};
use arka_application::dto::RunStateDto;
use arka_application::queries::{
    BrowseSource, GetPlan, GetPlanDetail, GetRunDetail, GetSchematic, GetServer, GetSettings,
    ListActivity, ListPlans, ListRunOutcomes, ListServerGroups, ListServers, ListVersions,
    PreviewFileSelection, PreviewRetention, PreviewSchedule,
};
use arka_infrastructure::secrets::MemorySecretStore;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::SubscriberExt;

const UPDATE_ENV: &str = "ARKA_UPDATE_FIXTURES";

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../ui/src/lib/tauri/__fixtures__/responses.json")
}

/// An input exactly as the UI sends it.
fn input<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("the UI input deserializes")
}

fn to_json<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap()
}

fn ipc_error(error: AppError) -> Value {
    to_json(&IpcError::from(error))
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

/// `RunPlanNow`, then waits until the run succeeded and the executor is idle.
async fn run_now(backend: &Backend, plan_id: &str) -> String {
    let run_id = backend
        .dispatch(RunPlanNow {
            plan_id: plan_id.to_owned(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    let (state, error) = eventually("the run to finish", 60, || async {
        let d = backend
            .ask(GetRunDetail {
                run_id: run_id.clone(),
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
    assert_eq!(state, RunStateDto::Succeeded, "{error:?}");
    eventually("the executor to be idle", 30, || async {
        backend.executor().active_runs().is_empty().then_some(())
    })
    .await;
    run_id
}

fn write_site(root: &Path) {
    for (path, bytes) in [
        ("index.html", 2_000),
        ("about.html", 1_200),
        ("css/app.css", 4_096),
        ("img/logo.png", 12_000),
        ("cache/page.tmp", 300),
    ] {
        let file = root.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, vec![b'a'; bytes]).unwrap();
    }
}

/// The last payload of every UI event.
fn last_events(events: &[UiEvent]) -> Value {
    let mut out = Map::new();
    for event in events {
        out.insert(event.name().to_owned(), event.payload().unwrap());
    }
    Value::Object(out)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn real_responses_for_the_ui_mappers() {
    let dir = tempfile::tempdir().unwrap();
    let subscriber = tracing_subscriber::registry()
        .with(RunLogLayer::new(&dir.path().join("runs")).with_filter(run_log_targets()));
    tracing::subscriber::set_global_default(subscriber).unwrap();
    let site = dir.path().join("site");
    write_site(&site);
    let site = site.to_string_lossy().into_owned();

    let emitter = Arc::new(RecordingEmitter::new());
    let backend = Backend::start(BackendConfig::in_dir(
        dir.path(),
        Arc::new(MemorySecretStore::new()),
        emitter.clone(),
    ))
    .await
    .unwrap();
    let mut out = Map::new();

    // First use: nothing yet.
    out.insert(
        "getSchematicEmpty".into(),
        to_json(&backend.ask(GetSchematic).await.unwrap()),
    );

    // --- Server group and server ------------------------------------------------------------
    let group_id = backend
        .dispatch(input::<CreateServerGroup>(
            json!({ "name": "Producción", "color": { "kind": "palette", "color": "identity-8" } }),
        ))
        .await
        .unwrap()
        .to_string();
    let server_id = backend
        .dispatch(input::<RegisterServer>(json!({
            "name": "mac-local",
            "host": "localhost",
            "accesses": [{ "kind": "local" }],
            "groupId": group_id,
        })))
        .await
        .unwrap()
        .to_string();
    // Its own icon (the colour is inherited from the group).
    backend
        .dispatch(input::<SetServerAppearance>(json!({
            "serverId": server_id,
            "appearance": { "color": null, "icon": { "kind": "library", "key": "store" } },
        })))
        .await
        .unwrap();
    let tested = backend
        .dispatch(input::<TestAccess>(
            json!({ "serverId": server_id, "kind": "local" }),
        ))
        .await
        .unwrap();
    out.insert("testAccess".into(), to_json(&tested));
    let browse = backend
        .ask(input::<BrowseSource>(json!({
            "serverId": server_id, "access": "local", "path": site,
        })))
        .await
        .unwrap();
    out.insert("browseSource".into(), to_json(&browse));
    let selection = backend
        .ask(input::<PreviewFileSelection>(json!({
            "serverId": server_id, "access": "local", "root": site,
            "include": ["**/*"], "exclude": ["**/*.tmp"],
        })))
        .await
        .unwrap();
    assert_eq!(selection.files, 4);
    out.insert("previewFileSelection".into(), to_json(&selection));

    // --- Task ------------------------------------------------------------------------------
    let plan_id = backend
        .dispatch(input::<CreatePlan>(json!({
            "serverId": server_id,
            "name": "site",
            "source": {
                "kind": "files", "access": "local", "root": site,
                "include": ["**/*"], "exclude": ["**/*.tmp"],
                "followSymlinks": false, "preserveMetadata": true,
            },
            "schedule": { "type": "cron", "expr": "15 3 * * *" },
            "retention": { "keepLast": 7, "minKeep": 1 },
            "options": {
                "compression": "deflate", "level": 6,
                "runTimeoutSecs": 3600, "maxRetries": 2,
            },
        })))
        .await
        .unwrap()
        .to_string();
    backend
        .dispatch(input::<UpdatePlan>(json!({
            "planId": plan_id,
            "name": "site",
            "schedule": { "type": "cron", "expr": "15 3 * * 1,3,5" },
        })))
        .await
        .unwrap();
    let first_run = run_now(&backend, &plan_id).await;
    let run_id = run_now(&backend, &plan_id).await;
    assert_ne!(first_run, run_id);

    // `rm_versions` is projected asynchronously (outbox relay): wait for both versions.
    let versions = eventually("both versions in the registry", 30, || async {
        let v = backend
            .ask(input::<ListVersions>(json!({
                "filter": { "planId": plan_id },
                "page": { "page": 0, "pageSize": 200 },
            })))
            .await
            .unwrap();
        (v.total == 2).then_some(v)
    })
    .await;
    let oldest = versions.items.last().unwrap().id.clone();
    backend
        .dispatch(PinVersion {
            version_id: oldest.clone(),
        })
        .await
        .unwrap();

    // Let the projections catch up (pin, last run).
    eventually("the projections", 30, || async {
        let v = backend
            .ask(input::<ListVersions>(json!({
                "filter": { "pinnedOnly": true },
                "page": { "page": 0, "pageSize": 10 },
            })))
            .await
            .unwrap();
        (v.total == 1).then_some(())
    })
    .await;

    // --- Every query of the UI --------------------------------------------------------------
    out.insert(
        "getSchematic".into(),
        to_json(&backend.ask(GetSchematic).await.unwrap()),
    );
    out.insert(
        "listPlans".into(),
        to_json(&backend.ask(ListPlans::default()).await.unwrap()),
    );
    out.insert(
        "getPlan".into(),
        to_json(
            &backend
                .ask(GetPlan {
                    plan_id: plan_id.clone(),
                })
                .await
                .unwrap(),
        ),
    );
    out.insert(
        "getPlanDetail".into(),
        to_json(
            &backend
                .ask(GetPlanDetail {
                    plan_id: plan_id.clone(),
                })
                .await
                .unwrap(),
        ),
    );
    for (name, schedule) in [
        (
            "previewScheduleCron",
            json!({ "type": "cron", "expr": "15 3 * * 1,3,5" }),
        ),
        (
            "previewScheduleInterval",
            json!({ "type": "interval", "everySecs": 21_600 }),
        ),
        ("previewScheduleManual", json!({ "type": "manual" })),
    ] {
        let preview = backend
            .ask(input::<PreviewSchedule>(json!({ "schedule": schedule })))
            .await
            .unwrap();
        out.insert(name.into(), to_json(&preview));
    }
    out.insert(
        "previewRetention".into(),
        to_json(
            &backend
                .ask(input::<PreviewRetention>(json!({
                    "planId": plan_id, "retention": { "keepLast": 1 },
                })))
                .await
                .unwrap(),
        ),
    );
    out.insert(
        "getRunDetail".into(),
        to_json(
            &backend
                .ask(GetRunDetail {
                    run_id: run_id.clone(),
                })
                .await
                .unwrap(),
        ),
    );
    out.insert(
        "listRunOutcomes".into(),
        to_json(
            &backend
                .ask(input::<ListRunOutcomes>(json!({
                    "from": "2000-01-01T00:00:00Z", "planIds": [plan_id],
                })))
                .await
                .unwrap(),
        ),
    );
    out.insert(
        "listVersions".into(),
        to_json(
            &backend
                .ask(input::<ListVersions>(json!({
                    "filter": { "serverId": server_id, "kind": "files", "statuses": ["available"] },
                    "page": { "page": 0, "pageSize": 200 },
                })))
                .await
                .unwrap(),
        ),
    );
    out.insert(
        "listActivity".into(),
        to_json(
            &backend
                .ask(input::<ListActivity>(json!({
                    "filter": { "categories": ["run", "config", "system"], "minLevel": "info" },
                    "page": { "page": 0, "pageSize": 200 },
                })))
                .await
                .unwrap(),
        ),
    );
    out.insert(
        "listServers".into(),
        to_json(&backend.ask(ListServers::default()).await.unwrap()),
    );
    out.insert(
        "listServerGroups".into(),
        to_json(&backend.ask(ListServerGroups).await.unwrap()),
    );
    out.insert(
        "getServer".into(),
        to_json(
            &backend
                .ask(GetServer {
                    server_id: server_id.clone(),
                })
                .await
                .unwrap(),
        ),
    );
    out.insert(
        "getSettings".into(),
        to_json(&backend.ask(GetSettings).await.unwrap()),
    );
    let root = dir.path().to_string_lossy().into_owned();
    let info = AppInfoDto {
        name: "Arka".into(),
        version: env!("CARGO_PKG_VERSION").into(),
        identifier: "com.arka.backup".into(),
        build: "debug".into(),
        os: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        data_dir: root.clone(),
        database_path: format!("{root}/arka.db"),
        logs_dir: format!("{root}/logs"),
        default_repository_root: format!("{root}/ArkaBackups"),
        default_staging_dir: format!("{root}/staging"),
        launch_at_login: false,
    };
    out.insert("getAppInfo".into(), to_json(&info));
    out.insert(
        "getDiagnostics".into(),
        to_json(&DiagnosticsDto::new(info, backend.diagnostics().await)),
    );

    // --- Errors ----------------------------------------------------------------------------
    let has_plans = backend
        .dispatch(RemoveServer {
            server_id: server_id.clone(),
        })
        .await
        .unwrap_err();
    let mut errors = Map::new();
    errors.insert("serverHasPlans".into(), ipc_error(has_plans));
    let missing = backend
        .ask(GetPlan {
            plan_id: "00000000-0000-0000-0000-000000000000".into(),
        })
        .await
        .unwrap_err();
    errors.insert("notFound".into(), ipc_error(missing));
    out.insert("errors".into(), Value::Object(errors));

    // --- Events ----------------------------------------------------------------------------
    eventually("a repository status", 10, || async {
        emitter
            .events()
            .iter()
            .any(|e| matches!(e, UiEvent::RepositoryStatus(_)))
            .then_some(())
    })
    .await;
    out.insert("events".into(), last_events(&emitter.events()));
    backend.shutdown().await;

    // --- Fixture ---------------------------------------------------------------------------
    let path = fixture_path();
    if std::env::var_os(UPDATE_ENV).is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let text = serde_json::to_string_pretty(&Value::Object(out)).unwrap();
        std::fs::write(&path, format!("{text}\n")).unwrap();
        println!("fixture written to {}", path.display());
    } else {
        let stored: Value = serde_json::from_str(
            &std::fs::read_to_string(&path)
                .unwrap_or_else(|_| panic!("missing {}: run with {UPDATE_ENV}=1", path.display())),
        )
        .unwrap();
        for key in out.keys() {
            assert!(
                stored.get(key).is_some(),
                "{key} is missing from the fixture: run with {UPDATE_ENV}=1"
            );
        }
    }
}
