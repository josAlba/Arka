//! The space watch and the notification centre end to end on the headless backend (SDD §10.9, §10.10):
//!
//! - this Mac is measured by the repository monitor and every server by `CheckSpaceNow`,
//!   which runs alongside the backups of the same server (multi-thread runtime) without
//!   ever competing for its slot, and never connects when the watch is off;
//! - a failed copy opens an alert (with its names), notifies **once** (no duplicate from the
//!   raw event), and the next correct copy resolves it; reading and clearing work.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::{RecordingEmitter, UiEvent};
use arka_app::{Backend, BackendConfig};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow};
use arka_application::dto::RunStateDto;
use arka_application::ops::alerts::dto::{AlertKindDto, AlertStateDto};
use arka_application::ops::commands::{ClearResolvedAlerts, MarkAlertsRead};
use arka_application::ops::dto::NotificationTargetDto;
use arka_application::ops::queries::{AlertFilterInput, GetAlertSummary, ListAlerts};
use arka_application::ports::PageRequest;
use arka_application::queries::GetRunDetail;
use arka_application::space::commands::{CheckSpaceNow, SetSpaceWatch};
use arka_application::space::dto::{SpaceLevelDto, SpaceSubjectKindDto, SpaceSubjectRefDto};
use arka_application::space::queries::GetSpaceOverview;
use arka_domain::tasks::RemotePath;
use arka_infrastructure::secrets::MemorySecretStore;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn input<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("the UI input deserializes")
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

async fn start(dir: &Path) -> (Arc<Backend>, Arc<RecordingEmitter>) {
    let emitter = Arc::new(RecordingEmitter::new());
    let backend = Backend::start(BackendConfig::in_dir(
        dir,
        Arc::new(MemorySecretStore::new()),
        emitter.clone(),
    ))
    .await
    .unwrap();
    (Arc::new(backend), emitter)
}

/// A Local server and a files task over `site` (manual schedule).
async fn local_task(backend: &Backend, site: &Path, name: &str) -> (String, String) {
    let server_id = backend
        .dispatch(input::<RegisterServer>(json!({
            "name": "mac-local", "host": "localhost", "accesses": [{ "kind": "local" }],
        })))
        .await
        .unwrap()
        .to_string();
    let plan_id = task(backend, &server_id, site, name).await;
    (server_id, plan_id)
}

/// Another files task of the same server.
async fn task(backend: &Backend, server_id: &str, site: &Path, name: &str) -> String {
    backend
        .dispatch(input::<CreatePlan>(json!({
            "serverId": server_id,
            "name": name,
            "source": { "kind": "files", "access": "local", "root": site.to_string_lossy() },
            "schedule": { "type": "manual" },
            "retention": { "minKeep": 1 },
        })))
        .await
        .unwrap()
        .to_string()
}

/// Runs the task now and waits for its end; the detail (error and log) explains a failure.
async fn run(backend: &Backend, plan_id: &str) -> arka_application::dto::RunDetailDto {
    let run = eventually("the run to be queued", 30, || async {
        backend
            .dispatch(RunPlanNow {
                plan_id: plan_id.to_owned(),
                trigger: None,
            })
            .await
            .ok()
            .map(|id| id.to_string())
    })
    .await;
    eventually("the run", 60, || async {
        let detail = backend
            .ask(GetRunDetail {
                run_id: run.clone(),
            })
            .await
            .ok()?;
        matches!(detail.state, RunStateDto::Succeeded | RunStateDto::Failed).then_some(detail)
    })
    .await
}

fn server_ref(id: &str) -> SpaceSubjectRefDto {
    SpaceSubjectRefDto {
        kind: SpaceSubjectKindDto::Server,
        id: id.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn measures_run_alongside_the_backups_of_the_same_server() {
    let dir = tempfile::tempdir().unwrap();
    let site = tempfile::tempdir().unwrap();
    for i in 0..200 {
        std::fs::write(site.path().join(format!("f{i}.txt")), "x".repeat(4096)).unwrap();
    }
    let (backend, _emitter) = start(dir.path()).await;
    // This Mac: the repository monitor measures it right away.
    let mac = eventually("this Mac to be measured", 30, || async {
        let o = backend
            .ask(GetSpaceOverview {
                subject: Some(SpaceSubjectRefDto {
                    kind: SpaceSubjectKindDto::ThisMac,
                    id: "this-mac".into(),
                }),
            })
            .await
            .ok()?;
        o.subjects.into_iter().find(|s| !s.paths.is_empty())
    })
    .await;
    assert_ne!(mac.level, SpaceLevelDto::Unknown);

    let (server_id, shop) = local_task(&backend, site.path(), "shop").await;
    let crm = task(&backend, &server_id, site.path(), "crm").await;
    // Copies and measures of the same server at once.
    let mut tasks = Vec::new();
    for plan in [shop.clone(), crm.clone(), shop.clone(), crm.clone()] {
        let b = backend.clone();
        tasks.push(tokio::spawn(async move { run(&b, &plan).await }));
    }
    let mut checks = Vec::new();
    for _ in 0..8 {
        let (b, id) = (backend.clone(), server_id.clone());
        checks.push(tokio::spawn(async move {
            b.dispatch(CheckSpaceNow {
                subject: server_ref(&id),
            })
            .await
        }));
    }
    for task in tasks {
        let done = task.await.unwrap();
        assert_eq!(done.state, RunStateDto::Succeeded, "{:?}", done.error);
    }
    let mut measured = 0;
    for check in checks {
        match check.await.unwrap() {
            Ok(dto) => {
                measured += 1;
                assert!(dto.paths.iter().all(|p| p.unavailable.is_none()), "{dto:?}");
                let paths: Vec<_> = dto.paths.iter().map(|p| p.path.clone()).collect();
                // Paths are reported in the stored form (`/C:/Users/…` on Windows).
                let stored = RemotePath::new(site.path().to_string_lossy()).unwrap();
                assert_eq!(paths, [stored.as_str().to_owned(), "~".into()]);
            }
            Err(e) => assert_eq!(e.code(), "server_busy", "{e}"),
        }
    }
    assert!(measured > 0, "some measure got the slot");

    // The watch off: nothing is measured (no connection) and the panel shows nothing.
    backend
        .dispatch(SetSpaceWatch {
            subject: server_ref(&server_id),
            enabled: false,
            policy: None,
        })
        .await
        .unwrap();
    let err = backend
        .dispatch(CheckSpaceNow {
            subject: server_ref(&server_id),
        })
        .await
        .unwrap_err();
    assert_eq!(err.code(), "validation");
    let overview = eventually("the rows to go", 30, || async {
        let o = backend
            .ask(GetSpaceOverview {
                subject: Some(server_ref(&server_id)),
            })
            .await
            .ok()?;
        o.subjects[0].paths.is_empty().then_some(o)
    })
    .await;
    assert!(!overview.subjects[0].enabled);
    backend.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_copy_opens_one_alert_notified_once_and_the_next_one_resolves_it() {
    let dir = tempfile::tempdir().unwrap();
    let site = tempfile::tempdir().unwrap();
    std::fs::write(site.path().join("index.php"), "<?php echo 1;").unwrap();
    let (backend, emitter) = start(dir.path()).await;
    let (_, plan) = local_task(&backend, site.path(), "shop").await;
    // The folder disappears: the copy fails.
    let moved = site.path().with_extension("moved");
    std::fs::rename(site.path(), &moved).unwrap();
    let failed = run(&backend, &plan).await;
    assert_eq!(failed.state, RunStateDto::Failed, "{failed:#?}");
    let open = AlertFilterInput {
        open_only: true,
        ..AlertFilterInput::default()
    };
    let page = |filter: AlertFilterInput| {
        let b = backend.clone();
        async move {
            b.ask(ListAlerts {
                filter,
                page: PageRequest::first(50),
            })
            .await
            .unwrap()
        }
    };
    let alert = eventually("the alert", 30, || async {
        page(open.clone()).await.items.into_iter().next()
    })
    .await;
    assert_eq!(alert.kind, AlertKindDto::RunFailed);
    assert_eq!(alert.params["planName"], "shop");
    assert_eq!(alert.params["serverName"], "mac-local");
    assert_eq!(alert.title_key, "alerts.kind.runFailed");
    // One system notification, pointing at the alert (not one per event).
    let notified = eventually("the notification", 30, || async {
        let shown: Vec<_> = emitter
            .events()
            .into_iter()
            .filter_map(|e| match e {
                UiEvent::AppNotification(n) => Some(n),
                _ => None,
            })
            .collect();
        (!shown.is_empty()).then_some(shown)
    })
    .await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(notified.len(), 1, "{notified:?}");
    assert_eq!(
        notified[0].target,
        Some(NotificationTargetDto::Alert {
            alert_id: alert.id.clone()
        })
    );
    let summary = backend.ask(GetAlertSummary).await.unwrap();
    assert_eq!((summary.unread, summary.open_critical), (1, 1));
    assert_eq!(
        backend
            .dispatch(MarkAlertsRead { alert_ids: None })
            .await
            .unwrap(),
        1
    );
    eventually("the bell to calm down", 30, || async {
        (backend.ask(GetAlertSummary).await.ok()?.unread == 0).then_some(())
    })
    .await;

    // The folder is back: the next copy resolves the alert by itself.
    std::fs::rename(&moved, site.path()).unwrap();
    let done = run(&backend, &plan).await;
    assert_eq!(
        done.state,
        RunStateDto::Succeeded,
        "error: {:?}\nlog: {:#?}",
        done.error,
        done.log
    );
    eventually("the resolution", 30, || async {
        page(open.clone()).await.items.is_empty().then_some(())
    })
    .await;
    let all = page(AlertFilterInput::default()).await;
    assert_eq!(all.total, 1);
    assert_eq!(all.items[0].state, AlertStateDto::Resolved);
    // "Limpiar resueltas".
    assert_eq!(
        backend
            .dispatch(ClearResolvedAlerts::default())
            .await
            .unwrap(),
        1
    );
    eventually("the list to empty", 30, || async {
        (page(AlertFilterInput::default()).await.total == 0).then_some(())
    })
    .await;
    backend.shutdown().await;
}
