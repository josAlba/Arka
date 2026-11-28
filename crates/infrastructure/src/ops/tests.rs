#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use arka_application::AppError;
use arka_application::dto::{VersionStatusDto, timestamp};
use arka_application::ops::dto::{IndexIntegrityDto, VersionIntegrityDto};
use arka_application::ops::ports::{
    IndexIntegrity, IntegrityOutcome, RepositoryScanner, ScanOrigin, VerificationRunner,
    VersionVerifier,
};
use arka_application::ops::testing::RecordingActivity;
use arka_application::ports::{StoreError, TransferContext};
use arka_application::testing::{TestEnv, mysql_access};
use arka_domain::catalog::RepositoryPath;
use arka_domain::shared::{Sha256, VersionId};
use async_trait::async_trait;
use chrono::{NaiveDate, TimeDelta};
use sha2::Digest as _;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::repository::{LocalStorage, StoreConfig, VolumeDestination};

fn store(root: &Path) -> Arc<VolumeDestination> {
    Arc::new(VolumeDestination::new(Arc::new(LocalStorage::new(
        StoreConfig::new(root),
    ))))
}

fn hex(bytes: &[u8]) -> String {
    sha2::Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A zip with `manifest.json` and `.arka/index.sqlite` (any bytes), and its `.sha256`.
fn write_zip(dir: &Path, name: &str, manifest: &str, index: &[u8]) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    let options = zip::write::SimpleFileOptions::default();
    zip.start_file("manifest.json", options).unwrap();
    zip.write_all(manifest.as_bytes()).unwrap();
    zip.start_file(".arka/index.sqlite", options).unwrap();
    zip.write_all(index).unwrap();
    zip.finish().unwrap();
    let digest = hex(&std::fs::read(&path).unwrap());
    std::fs::write(
        format!("{}.sha256", path.display()),
        format!("{digest}  {name}\n"),
    )
    .unwrap();
    path
}

fn manifest(run: &str, plan: &str) -> String {
    format!(
        r#"{{"format":"arka-backup","format_version":1,"run_id":"{run}",
            "plan":{{"id":"{plan}","name":"shop (MySQL)"}},
            "server":{{"id":"01936f6e-0000-7000-8000-000000000001","name":"web-01","host":"10.0.0.12"}},
            "kind":"database","created_at":"2026-11-26T03:15:00Z",
            "source":{{"engine":"mysql","server_version":"8.4.3","database":"shop","tables":2,"rows":10,"excluded_data":[]}},
            "original_size":5000,"entries":[]}}"#
    )
}

fn ctx() -> TransferContext {
    TransferContext::detached(CancellationToken::new())
}

#[tokio::test]
async fn the_verifier_detects_one_changed_byte_a_missing_file_and_repairs_the_index() {
    let dir = tempfile::tempdir().unwrap();
    let plan_dir = dir.path().join("web-01").join("db-shop");
    let zip = write_zip(
        &plan_dir,
        "2026-11-26_031500.zip",
        &manifest("r", "p"),
        b"INDEX-1",
    );
    let sha = Sha256::new(hex(&std::fs::read(&zip).unwrap())).unwrap();
    let file = RepositoryPath::new("web-01/db-shop/2026-11-26_031500.zip").unwrap();
    let verifier = VolumeVerifier::new(store(dir.path()));

    let report = verifier.verify(&file, &sha, &ctx()).await.unwrap();
    assert_eq!(report.outcome, IntegrityOutcome::Intact);
    assert_eq!(report.index, IndexIntegrity::Absent, "no sidecar yet");

    // The sidecar equals the copy inside the zip.
    let sidecar = plan_dir.join("2026-11-26_031500.index.sqlite");
    std::fs::write(&sidecar, b"INDEX-1").unwrap();
    assert_eq!(
        verifier.verify(&file, &sha, &ctx()).await.unwrap().index,
        IndexIntegrity::Intact
    );
    // A damaged sidecar is regenerated from the zip.
    std::fs::write(&sidecar, b"INDEX-X").unwrap();
    assert_eq!(
        verifier.verify(&file, &sha, &ctx()).await.unwrap().index,
        IndexIntegrity::Repaired
    );
    assert_eq!(std::fs::read(&sidecar).unwrap(), b"INDEX-1");

    // One byte changed.
    let mut bytes = std::fs::read(&zip).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 0x01;
    std::fs::write(&zip, &bytes).unwrap();
    let report = verifier.verify(&file, &sha, &ctx()).await.unwrap();
    assert!(matches!(report.outcome, IntegrityOutcome::Corrupt { ref actual } if actual != &sha));

    // Gone.
    std::fs::remove_file(&zip).unwrap();
    assert_eq!(
        verifier.verify(&file, &sha, &ctx()).await.unwrap().outcome,
        IntegrityOutcome::Missing
    );

    // An unmounted repository is not a missing version.
    let gone = VolumeVerifier::new(store(&dir.path().join("not-mounted")));
    assert!(matches!(
        gone.verify(&file, &sha, &ctx()).await,
        Err(StoreError::Unavailable(_))
    ));
}

#[tokio::test]
async fn the_scanner_reads_manifests_and_hashes_versions_without_sidecar() {
    let dir = tempfile::tempdir().unwrap();
    let run = arka_domain::shared::RunId::new();
    let plan = arka_domain::shared::PlanId::new();
    let plan_dir = dir.path().join("web-01").join("db-shop");
    let zip = write_zip(
        &plan_dir,
        "2026-11-26_031500.zip",
        &manifest(&run.to_string(), &plan.to_string()),
        b"I",
    );
    let sha = hex(&std::fs::read(&zip).unwrap());
    // Without its .sha256: hashed.
    let other = write_zip(
        &plan_dir,
        "2026-11-27_031500.zip",
        &manifest(&run.to_string(), &plan.to_string()),
        b"J",
    );
    std::fs::remove_file(format!("{}.sha256", other.display())).unwrap();
    // Not a version of Arka.
    std::fs::write(plan_dir.join("notes.zip"), b"not a zip").unwrap();
    // Ignored: temporary files, hidden folders, other extensions.
    std::fs::write(plan_dir.join("2026-11-28_031500.zip.partial"), b"x").unwrap();
    std::fs::create_dir_all(dir.path().join(".arka-keys")).unwrap();

    let scan = VolumeScanner::new(store(dir.path())).scan().await.unwrap();
    assert_eq!(scan.versions.len(), 2, "{scan:?}");
    let first = &scan.versions[0];
    assert_eq!(first.file.as_str(), "web-01/db-shop/2026-11-26_031500.zip");
    assert_eq!(first.origin, ScanOrigin::Manifest);
    assert_eq!(first.sha256.as_str(), sha);
    assert_eq!(first.run_id, Some(run));
    assert_eq!(first.plan_id, Some(plan));
    assert_eq!(first.plan_name.as_deref(), Some("shop (MySQL)"));
    assert_eq!(first.original_size.bytes(), 5000);
    assert_eq!(
        first.created_at.map(timestamp).as_deref(),
        Some("2026-11-26T03:15:00Z")
    );
    let second = &scan.versions[1];
    assert_eq!(second.sha256.as_str(), hex(&std::fs::read(&other).unwrap()));
    assert_eq!(scan.unreadable.len(), 1);
    assert_eq!(scan.unreadable[0].file, "web-01/db-shop/notes.zip");

    let gone = VolumeScanner::new(store(&dir.path().join("nope")));
    assert!(matches!(gone.scan().await, Err(StoreError::Unavailable(_))));
}

// --- The verification service -------------------------------------------------------------

/// Counts the verifications; corrupt for the versions it is told.
#[derive(Default)]
struct CountingDispatcher {
    calls: AtomicU32,
    corrupt: std::sync::Mutex<Vec<VersionId>>,
    unavailable: std::sync::atomic::AtomicBool,
}

#[async_trait]
impl VerifyDispatcher for CountingDispatcher {
    async fn verify(&self, version: VersionId) -> Result<VersionIntegrityDto, AppError> {
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(AppError::Unavailable("disk".into()));
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        let corrupt = self.corrupt.lock().unwrap().contains(&version);
        Ok(VersionIntegrityDto {
            version_id: version.to_string(),
            status: if corrupt {
                VersionStatusDto::Corrupt
            } else {
                VersionStatusDto::Available
            },
            index: IndexIntegrityDto::Absent,
            checked_at: String::new(),
        })
    }
}

fn service(
    env: &TestEnv,
    dispatcher: Arc<CountingDispatcher>,
    hour: u32,
) -> (Arc<VerificationService>, Arc<RecordingActivity>) {
    let activity = Arc::new(RecordingActivity::default());
    let svc = VerificationService::new(VerificationDeps {
        catalog: env.versions.clone(),
        runs: env.runs.clone(),
        settings: env.settings.clone(),
        log: Arc::new(MemoryVerificationLog::default()),
        activity: activity.clone(),
        dispatcher,
        clock: env.clock.clone(),
    })
    .with_timing(VerificationTiming {
        tick: Duration::from_millis(20),
        pause: Duration::from_millis(1),
        busy_poll: Duration::from_millis(10),
    })
    .with_local_time(Arc::new(move |_| {
        NaiveDate::from_ymd_opt(2026, 11, 27)
            .unwrap()
            .and_hms_opt(hour, 30, 0)
            .unwrap()
    }));
    (Arc::new(svc), activity)
}

async fn eventually(what: &str, cond: impl Fn() -> bool) {
    for _ in 0..400 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for: {what}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_waits_for_the_runs_and_summarises() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    let a = env.seed_version(&plan, env.clock.now() - TimeDelta::days(2), 100);
    let b = env.seed_version(&plan, env.clock.now() - TimeDelta::days(1), 100);
    let deleted = env.seed_version(&plan, env.clock.now(), 100);
    env.seed_deleted(&deleted);
    let dispatcher = Arc::new(CountingDispatcher::default());
    dispatcher.corrupt.lock().unwrap().push(b.id());
    // 14:30, outside the quiet hours: a scheduled pass would not start, a manual one does.
    let (svc, activity) = service(&env, dispatcher.clone(), 14);
    // A backup is running: the pass waits.
    let other = env.seed_db_plan(&server, "crm");
    let run = env.queue_run(&other);
    let cancel = CancellationToken::new();
    let task = svc.clone().spawn(cancel.clone());
    assert!(svc.start());
    assert!(!svc.start(), "one pass at a time");
    eventually("the pass to start", || svc.progress().running).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(
        dispatcher.calls.load(Ordering::SeqCst),
        0,
        "not while a run is active"
    );
    assert_eq!(svc.progress().total, 2, "deleted versions are not verified");
    let mut finished = env.run(run);
    finished.cancel(env.clock.now()).unwrap();
    arka_application::ports::RunRepository::save(&*env.runs, &mut finished)
        .await
        .unwrap();
    eventually("the pass to end", || !svc.progress().running).await;
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 2);
    assert!(svc.progress().last_pass_at.is_some());
    assert_eq!(activity.keys(), vec!["verification.pass"]);
    assert!(
        activity.messages()[0].contains("1 corruptas"),
        "{:?}",
        activity.messages()
    );
    let _ = a;
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test]
async fn scheduled_passes_follow_the_quiet_hours() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    env.seed_version(&plan, env.clock.now(), 100);
    let dispatcher = Arc::new(CountingDispatcher::default());
    // 14:30: outside 01:00–06:00, nothing happens.
    let (outside, _) = service(&env, dispatcher.clone(), 14);
    let cancel = CancellationToken::new();
    let task = outside.clone().spawn(cancel.clone());
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 0);
    let next = outside.progress().next_pass_at.expect("a next pass");
    assert!(next >= env.clock.now());
    cancel.cancel();
    task.await.unwrap();
    // 03:30: due (never run) and inside the window.
    let (inside, _) = service(&env, dispatcher.clone(), 3);
    let cancel = CancellationToken::new();
    let task = inside.clone().spawn(cancel.clone());
    eventually("a scheduled pass", || {
        dispatcher.calls.load(Ordering::SeqCst) == 1
    })
    .await;
    eventually("the pass to end", || {
        inside.progress().last_pass_at.is_some()
    })
    .await;
    // Not due again until a week later.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 1);
    env.clock.advance(TimeDelta::days(8));
    eventually("the weekly pass", || {
        dispatcher.calls.load(Ordering::SeqCst) == 2
    })
    .await;
    // Disabled: nothing.
    env.settings.update(|s| s.verification.enabled = false);
    env.clock.advance(TimeDelta::days(8));
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(dispatcher.calls.load(Ordering::SeqCst), 2);
    assert_eq!(inside.progress().next_pass_at, None);
    cancel.cancel();
    task.await.unwrap();
}

#[tokio::test]
async fn an_unavailable_repository_interrupts_the_pass() {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![mysql_access()]);
    let plan = env.seed_db_plan(&server, "shop");
    env.seed_version(&plan, env.clock.now(), 100);
    let dispatcher = Arc::new(CountingDispatcher::default());
    dispatcher.unavailable.store(true, Ordering::SeqCst);
    let (svc, activity) = service(&env, dispatcher, 3);
    let summary = svc.run_pass(true, &CancellationToken::new()).await;
    assert!(!summary.complete);
    assert_eq!(summary.checked, 0);
    assert!(
        svc.progress().last_pass_at.is_none(),
        "an interrupted pass does not count"
    );
    assert!(activity.keys().is_empty());
}
