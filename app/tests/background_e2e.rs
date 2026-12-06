//! Arka in the background on the headless backend (SDD §14.15): the pause is persisted, recorded in the
//! activity log and seen by the scheduler; "Copiar ahora" still works while paused; the
//! quick panel (`GetTrayStatus`) shows the pause and the copies; and the quit question
//! counts what is in progress.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use arka_time::{SignedDuration, Timestamp};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::RecordingEmitter;
use arka_app::{Backend, BackendConfig};
use arka_application::background::commands::{PauseSchedule, ResumeSchedule};
use arka_application::background::ports::SchedulePauseStore;
use arka_application::background::queries::GetTrayStatus;
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow};
use arka_application::dto::RunStateDto;
use arka_application::ports::ActivityPageRequest;
use arka_application::queries::{ActivityFilterInput, GetRunDetail, ListActivity};
use arka_infrastructure::secrets::MemorySecretStore;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn input<T: DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("the UI input deserializes")
}

async fn start(dir: &Path) -> Arc<Backend> {
    let backend = Backend::start(BackendConfig::in_dir(
        dir,
        Arc::new(MemorySecretStore::new()),
        Arc::new(RecordingEmitter::new()),
    ))
    .await
    .unwrap();
    Arc::new(backend)
}

fn in_an_hour() -> String {
    arka_time::format_rfc3339(Timestamp::now() + SignedDuration::from_hours(1))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_pause_survives_a_restart_and_copiar_ahora_still_works() {
    let dir = tempfile::tempdir().unwrap();
    let site = tempfile::tempdir().unwrap();
    std::fs::write(site.path().join("index.html"), "hola").unwrap();
    {
        let backend = start(dir.path()).await;
        backend
            .dispatch(PauseSchedule {
                until: Some(in_an_hour()),
            })
            .await
            .unwrap();
        let status = backend.ask(GetTrayStatus).await.unwrap();
        assert!(status.pause.is_some());
        assert_eq!(status.plans.total, 0);
        backend.shutdown().await;
    }
    let backend = start(dir.path()).await;
    let status = backend.ask(GetTrayStatus).await.unwrap();
    assert!(status.pause.unwrap().until.is_some(), "after a restart");
    assert!(backend.background().get().await.unwrap().is_some());

    // "Copiar ahora" is not a scheduled copy: it runs while paused.
    let server = backend
        .dispatch(input::<RegisterServer>(json!({
            "name": "mac-local", "host": "localhost", "accesses": [{ "kind": "local" }],
        })))
        .await
        .unwrap()
        .to_string();
    let plan = backend
        .dispatch(input::<CreatePlan>(json!({
            "serverId": server,
            "name": "web",
            "source": { "kind": "files", "access": "local", "root": site.path().to_string_lossy() },
            "schedule": { "type": "interval", "everySecs": 21_600 },
            "retention": { "minKeep": 1 },
        })))
        .await
        .unwrap()
        .to_string();
    let run = backend
        .dispatch(RunPlanNow {
            plan_id: plan.clone(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let detail = backend
            .ask(GetRunDetail {
                run_id: run.clone(),
            })
            .await
            .unwrap();
        if detail.state == RunStateDto::Succeeded {
            break;
        }
        assert!(
            detail.state != RunStateDto::Failed && Instant::now() < deadline,
            "{:?}",
            detail.state
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    // The plan reaches the tray through the schematic read model: wait for the
    // projection instead of assuming it ran before the copy finished.
    let deadline = Instant::now() + Duration::from_secs(10);
    let status = loop {
        let status = backend.ask(GetTrayStatus).await.unwrap();
        if status.plans.total == 1 {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "the plan was not projected into the tray status"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(status.plans.total, 1);
    assert_eq!(
        backend.active_work().await,
        (0, 0),
        "nothing left to ask about"
    );

    assert!(backend.dispatch(ResumeSchedule).await.unwrap());
    assert!(backend.ask(GetTrayStatus).await.unwrap().pause.is_none());
    let activity = backend
        .ask(ListActivity {
            filter: ActivityFilterInput::default(),
            page: ActivityPageRequest::first(200),
        })
        .await
        .unwrap();
    let messages: Vec<_> = activity
        .items
        .iter()
        .map(|a| a.message.as_str())
        .filter(|m| m.starts_with("Copias programadas"))
        .collect();
    assert_eq!(
        messages,
        vec![
            "Copias programadas reanudadas",
            "Copias programadas en pausa durante 1 h",
        ]
    );
    backend.shutdown().await;
}
