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
use arka_time::civil::Date;
use arka_time::{SignedDuration, Timestamp};
use async_trait::async_trait;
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
    /// Checks of the packs of the deduplicated repositories.
    checks: AtomicU32,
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

    async fn check_repositories(
        &self,
    ) -> Result<arka_application::storage::commands::RepositoriesCheckDto, AppError> {
        self.checks.fetch_add(1, Ordering::SeqCst);
        if self.unavailable.load(Ordering::SeqCst) {
            return Err(AppError::Unavailable("disk".into()));
        }
        Ok(arka_application::storage::commands::RepositoriesCheckDto {
            repositories: 1,
            packs_checked: 3,
            damaged_packs: 1,
            lost_chunks: 2,
            corrupt_copies: 1,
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
        Date::new(2026, 11, 27)
            .unwrap()
            .at(i8::try_from(hour).unwrap_or(0), 30, 0, 0)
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
    let a = env.seed_version(&plan, env.clock.now() - SignedDuration::from_hours(48), 100);
    let b = env.seed_version(&plan, env.clock.now() - SignedDuration::from_hours(24), 100);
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
    assert_eq!(
        dispatcher.checks.load(Ordering::SeqCst),
        1,
        "the packs once per pass, before the versions"
    );
    assert!(svc.progress().last_pass_at.is_some());
    assert_eq!(activity.keys(), vec!["verification.pass"]);
    assert!(
        activity.messages()[0].contains("1 corruptas")
            && activity.messages()[0]
                .contains("3 paquetes de copias incrementales leídos, 1 dañados"),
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
    env.clock.advance(SignedDuration::from_hours(192));
    eventually("the weekly pass", || {
        dispatcher.calls.load(Ordering::SeqCst) == 2
    })
    .await;
    // Disabled: nothing.
    env.settings.update(|s| s.verification.enabled = false);
    env.clock.advance(SignedDuration::from_hours(192));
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

/// A sidecar index of a version (what the pipeline writes next to it).
async fn write_index(path: &Path, version: VersionId, plan: &str) {
    use arka_application::ports::{
        IndexBackup, IndexMeta, IndexPlan, IndexServer, VersionIndexWriter,
    };
    let sink = crate::version_index::SqliteIndexWriter
        .create(path)
        .await
        .unwrap();
    sink.finish(IndexMeta {
        backup: IndexBackup {
            version_id: version.to_string(),
            run_id: arka_domain::shared::RunId::new().to_string(),
            created_at: Some(Timestamp::now()),
            kind: "database".into(),
            original_bytes: 4096,
            ..IndexBackup::default()
        },
        plan: IndexPlan {
            id: plan.to_owned(),
            name: "shop (MySQL)".into(),
            ..IndexPlan::default()
        },
        server: IndexServer {
            id: "01936f6e-0000-7000-8000-000000000001".into(),
            name: "web-01".into(),
            ..IndexServer::default()
        },
        ..IndexMeta::default()
    })
    .await
    .unwrap();
}

/// A destination on a server (here, this computer through its `RemoteFs`) without
/// `.arka/catalog.json` is walked like a volume: from the sidecar index, from the manifest
/// (the zip brought to a temporary folder) or hashed when it has no `.sha256`; encrypted
/// copies stay unreadable. With a catalog, the catalog is what counts.
#[tokio::test]
async fn a_server_without_catalog_is_walked_like_a_volume() {
    use arka_application::ports::DestinationStore;
    use arka_domain::inventory::{Access, Host};
    use arka_domain::tasks::RemotePath;

    let dir = tempfile::tempdir().unwrap();
    let root = dunce::canonicalize(dir.path()).unwrap().join("arka");
    let plan = arka_domain::shared::PlanId::new();
    let plan_dir = root.join("web-01").join("db-shop");
    let run = arka_domain::shared::RunId::new();
    // 1. With its sidecar index.
    let indexed = write_zip(
        &plan_dir,
        "2026-11-25_031500.zip",
        &manifest(&run.to_string(), &plan.to_string()),
        b"I",
    );
    let version = VersionId::new();
    write_index(
        &plan_dir.join("2026-11-25_031500.index.sqlite"),
        version,
        &plan.to_string(),
    )
    .await;
    // 2. Only its manifest.
    write_zip(
        &plan_dir,
        "2026-11-26_031500.zip",
        &manifest(&run.to_string(), &plan.to_string()),
        b"J",
    );
    // 3. Without its .sha256: hashed.
    let bare = write_zip(
        &plan_dir,
        "2026-11-27_031500.zip",
        &manifest(&run.to_string(), &plan.to_string()),
        b"K",
    );
    std::fs::remove_file(format!("{}.sha256", bare.display())).unwrap();
    // 4. Encrypted, 5. not a version of Arka, 6. hidden and temporary files.
    std::fs::write(plan_dir.join("2026-11-28_031500.zip.age"), b"age").unwrap();
    std::fs::write(plan_dir.join("notes.zip"), b"not a zip").unwrap();
    std::fs::write(plan_dir.join(".2026-11-29_031500.zip.arka-1.partial"), b"x").unwrap();
    std::fs::create_dir_all(root.join(".arka")).unwrap();

    let store = crate::destinations::RemoteDestinationStore::new(
        arka_domain::shared::DestinationId::new(),
        Host::parse("localhost").unwrap(),
        Access::local(),
        RemotePath::new(if cfg!(windows) {
            format!("/{}", root.to_string_lossy().replace('\\', "/"))
        } else {
            root.to_string_lossy().into_owned()
        })
        .unwrap(),
        Arc::new(crate::connectors::LocalConnector::new()),
        None,
        Arc::new(crate::secrets::MemorySecretStore::new()),
    );
    let scan = store.scan().await.unwrap();
    let files: Vec<&str> = scan.versions.iter().map(|v| v.file.as_str()).collect();
    assert_eq!(
        files,
        vec![
            "web-01/db-shop/2026-11-25_031500.zip",
            "web-01/db-shop/2026-11-26_031500.zip",
            "web-01/db-shop/2026-11-27_031500.zip",
        ]
    );
    let first = &scan.versions[0];
    assert_eq!(first.origin, ScanOrigin::Index);
    assert_eq!(first.version_id, Some(version));
    assert_eq!(
        first.sha256.as_str(),
        hex(&std::fs::read(&indexed).unwrap())
    );
    assert_eq!(scan.versions[1].origin, ScanOrigin::Manifest);
    assert_eq!(scan.versions[1].run_id, Some(run));
    assert_eq!(
        scan.versions[2].sha256.as_str(),
        hex(&std::fs::read(&bare).unwrap()),
        "hashed after bringing it here"
    );
    let unreadable: Vec<&str> = scan.unreadable.iter().map(|u| u.file.as_str()).collect();
    assert_eq!(
        unreadable,
        vec![
            "web-01/db-shop/2026-11-28_031500.zip.age",
            "web-01/db-shop/notes.zip"
        ]
    );
    assert!(scan.unreadable[0].reason.contains("catalog.json"));

    // An unreadable catalog is no catalog: walked too.
    std::fs::write(root.join(".arka").join("catalog.json"), b"{ not json").unwrap();
    assert_eq!(store.scan().await.unwrap().versions.len(), 3);
    // A catalog that reads: it describes what is kept (here, nothing).
    use arka_application::storage::ports::CatalogSnapshotCodec as _;
    let empty = crate::storage::JsonCatalogSnapshot.encode(&[]).unwrap();
    std::fs::write(root.join(".arka").join("catalog.json"), empty).unwrap();
    let scan = store.scan().await.unwrap();
    assert!(scan.versions.is_empty() && scan.unreadable.is_empty());
}
