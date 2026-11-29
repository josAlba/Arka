//! End-to-end test of the verification, the repair and the recovery of the incremental
//! deduplicated copies (ADR-013 §7, SDD §10.8, §10.11, §16.2, issue #36) through the
//! composition root, on volumes of this computer:
//!
//! - a truncated pack of *Este Mac* makes corrupt only the copies whose trees use it (the
//!   pen drive's copy and the older version stay available); "Reparar" copies its chunks
//!   back from the pen drive and the copies are available again; truncated again, the next
//!   copy stores them again by itself (self-repair) and the verification says so;
//! - the restore drill of a deduplicated version passes reading its sample from the chunks;
//! - another Arka with an empty keychain and an empty cache recovers from an encrypted
//!   destination ("Recuperar Arka"): it brings `key.age` back, `RebuildCatalog` finds the
//!   trees and its next copy reads and uploads nothing new.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use arka_app::events::RecordingEmitter;
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{
    AccessInput, OptionsInput, RetentionInput, ScheduleInput, SourceInput, TargetInput,
    TargetRoleInput, VersionFormatInput,
};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow};
use arka_application::dto::{AccessKindDto, RunStateDto, VersionDto};
use arka_application::ops::commands::{RebuildCatalog, VerifyVersion};
use arka_application::ports::PageRequest;
use arka_application::queries::{GetRunDetail, ListVersions, VersionFilterInput};
use arka_application::storage::commands::{
    AddDestination, ChangePlanTargets, CheckRepositories, RepairRepository,
};
use arka_application::storage::dto::{DestinationKindDto, DestinationLocationInput};
use arka_application::storage::ports::VolumeKind;
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_infrastructure::destinations::StaticVolumeWatcher;
use arka_infrastructure::secrets::MemorySecretStore;

const USB_UUID: &str = "1234-ABCD";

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

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// Deterministic pseudo-random bytes (SplitMix64).
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed;
    let mut out = Vec::with_capacity(len + 8);
    while out.len() < len {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        out.extend_from_slice(&(z ^ (z >> 31)).to_le_bytes());
    }
    out.truncate(len);
    out
}

/// Older than the "racy" window of the change detection, `minutes` ago (each change of a
/// file gets another date: the detection compares whole seconds).
fn age(path: &Path, minutes: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(minutes * 60))
        .unwrap();
}

fn files_under(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out
}

fn mount(watcher: &StaticVolumeWatcher, uuid: &str, name: &str, at: &Path) {
    std::fs::create_dir_all(at).unwrap();
    watcher.mount(StaticVolumeWatcher::volume(uuid, name, at, VolumeKind::Removable).unwrap());
}

async fn versions(backend: &Backend, plan: &str) -> Vec<VersionDto> {
    let mut items = backend
        .ask(ListVersions {
            filter: VersionFilterInput {
                plan_id: Some(plan.to_owned()),
                ..VersionFilterInput::default()
            },
            page: PageRequest::default(),
        })
        .await
        .unwrap()
        .items;
    items.sort_by(|a, b| (&a.created_at, &a.file).cmp(&(&b.created_at, &b.file)));
    items
}

fn copy_state(v: &VersionDto, destination: &str) -> Option<String> {
    v.copies
        .iter()
        .find(|c| c.destination_id == destination)
        .map(|c| c.state.clone())
}

async fn run(backend: &Backend, plan: &str) -> RunStateDto {
    let run = backend
        .dispatch(RunPlanNow {
            plan_id: plan.to_owned(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    eventually("the run to finish", 90, || async {
        let d = backend
            .ask(GetRunDetail {
                run_id: run.clone(),
            })
            .await
            .unwrap();
        matches!(
            d.state,
            RunStateDto::Succeeded | RunStateDto::Failed | RunStateDto::Cancelled
        )
        .then_some(d.state)
    })
    .await
}

async fn add_volume(backend: &Backend, name: &str, uuid: &str, kind: DestinationKindDto) -> String {
    backend
        .dispatch(AddDestination {
            name: name.into(),
            kind,
            location: DestinationLocationInput::Volume {
                volume_uuid: uuid.into(),
                root: "Arka".into(),
                share: None,
            },
        })
        .await
        .unwrap()
}

fn packs(root: &Path) -> Vec<PathBuf> {
    files_under(&root.join(".arka/dedup/packs"))
}

fn truncate(path: &Path) {
    let len = std::fs::metadata(path).unwrap().len();
    std::fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_len(len / 2)
        .unwrap();
}

async fn start(dir: &Path, repository: &Path, watcher: Arc<StaticVolumeWatcher>) -> Backend {
    let mut config = BackendConfig::in_dir(
        dir,
        Arc::new(MemorySecretStore::new()),
        Arc::new(RecordingEmitter::new()),
    );
    config.repository_root = repository.to_path_buf();
    config.volumes = Some(watcher);
    Backend::start(config).await.unwrap()
}

async fn dedup_plan(backend: &Backend, site: &Path) -> String {
    let server = backend
        .dispatch(RegisterServer {
            name: "este-mac".into(),
            host: "localhost".into(),
            tags: vec![],
            group_id: None,
            accesses: vec![AccessInput::Local { folder: None }],
        })
        .await
        .unwrap()
        .to_string();
    backend
        .dispatch(CreatePlan {
            server_id: server,
            name: "web".into(),
            source: SourceInput::Files {
                access: AccessKindDto::Local,
                root: s(site),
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
            retention: RetentionInput {
                keep_last: Some(10),
                ..RetentionInput::default()
            },
            options: Some(OptionsInput {
                format: Some(VersionFormatInput::Dedup),
                ..OptionsInput::default()
            }),
            enabled: None,
        })
        .await
        .unwrap()
        .to_string()
}

/// Waits until the copy of `version` in `destination` is in `state` (the registry is a
/// projection).
async fn copy_of(backend: &Backend, plan: &str, version: &str, destination: &str, state: &str) {
    eventually(&format!("the copy to be {state}"), 20, || async {
        let v = versions(backend, plan).await;
        let v = v.iter().find(|v| v.id == version)?;
        (copy_state(v, destination).as_deref() == Some(state)).then_some(())
    })
    .await;
}

/// The deduplication statistics of a version, as the registry keeps them.
fn dedup_stats(db: &Path, version: &str) -> serde_json::Value {
    let conn = rusqlite::Connection::open(db).unwrap();
    let json: String = conn
        .query_row(
            "SELECT dedup_json FROM versions WHERE id = ?1",
            [version],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&json).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn damaged_packs_corrupt_only_their_copies_and_are_repaired() {
    use arka_application::drill::commands::StartDrill;
    use arka_application::drill::queries::ListDrills;

    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    std::fs::create_dir_all(site.join("docs")).unwrap();
    std::fs::write(site.join("big.bin"), noise(3, 4 * 1024 * 1024)).unwrap();
    std::fs::write(site.join("index.html"), "<h1>hola</h1>").unwrap();
    std::fs::write(site.join("docs/a.bin"), noise(7, 600_000)).unwrap();
    for f in files_under(&site) {
        age(&f, 30);
    }
    let usb_mount = dir.path().join("Volumes/PENDRIVE");
    let watcher = Arc::new(StaticVolumeWatcher::new());
    mount(&watcher, USB_UUID, "PENDRIVE", &usb_mount);
    let repository = dir.path().join("ArkaBackups");
    let backend = start(dir.path(), &repository, watcher.clone()).await;
    let plan = dedup_plan(&backend, &site).await;
    let usb = add_volume(&backend, "Pendrive", USB_UUID, DestinationKindDto::UsbStick).await;
    let this_mac = THIS_MAC_DESTINATION.to_string();
    backend
        .dispatch(ChangePlanTargets {
            plan_id: plan.clone(),
            targets: vec![
                TargetInput {
                    destination_id: this_mac.clone(),
                    role: TargetRoleInput::Primary,
                    retention: None,
                },
                TargetInput {
                    destination_id: usb.clone(),
                    role: TargetRoleInput::Copy,
                    retention: None,
                },
            ],
        })
        .await
        .unwrap();

    // Two versions; the second adds a file whose chunks go to a pack of their own.
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let before: HashSet<PathBuf> = packs(&repository).into_iter().collect();
    let nuevo = site.join("nuevo.bin");
    std::fs::write(&nuevo, noise(99, 900_000)).unwrap();
    age(&nuevo, 20);
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let both = eventually("both copies of both versions", 20, || async {
        let v = versions(&backend, &plan).await;
        (v.len() == 2
            && v.iter()
                .all(|v| copy_state(v, &usb).as_deref() == Some("available")))
        .then_some(v)
    })
    .await;
    let (first, second) = (both[0].id.clone(), both[1].id.clone());
    let fresh: Vec<PathBuf> = packs(&repository)
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    assert_eq!(fresh.len(), 1, "{fresh:?}");

    // 1. The pack is truncated: the periodic check finds it, and only the copy of the
    // second version in *Este Mac* is corrupt (the version is still available in the
    // pen drive).
    truncate(&fresh[0]);
    let check = backend
        .dispatch(CheckRepositories::default())
        .await
        .unwrap();
    assert_eq!(check.damaged_packs, 1, "{check:?}");
    assert_eq!(check.corrupt_copies, 1, "{check:?}");
    copy_of(&backend, &plan, &second, &this_mac, "corrupt").await;
    copy_of(&backend, &plan, &first, &this_mac, "available").await;
    copy_of(&backend, &plan, &second, &usb, "available").await;
    // `VerifyVersion` agrees (the tree is fine, its chunks are not).
    backend
        .dispatch(VerifyVersion {
            version_id: second.clone(),
        })
        .await
        .unwrap();
    copy_of(&backend, &plan, &second, &this_mac, "corrupt").await;

    // 2. "Reparar": the chunks come back from the pen drive.
    let repaired = backend
        .dispatch(RepairRepository {
            destination_id: this_mac.clone(),
        })
        .await
        .unwrap();
    assert!(repaired.repaired_chunks >= 1, "{repaired:?}");
    assert_eq!(repaired.still_lost, 0, "{repaired:?}");
    assert_eq!(repaired.sources, vec!["Pendrive".to_owned()]);
    assert_eq!(repaired.restored_copies, 1);
    copy_of(&backend, &plan, &second, &this_mac, "available").await;

    // 3. Truncated again, with the pen drive away: the next copy stores the chunks again
    // by itself, and the verification sees the old version whole.
    let damaged: Vec<PathBuf> = packs(&repository)
        .into_iter()
        .filter(|p| !before.contains(p))
        .collect();
    assert_eq!(damaged.len(), 1);
    truncate(&damaged[0]);
    let check = backend
        .dispatch(CheckRepositories {
            destination_id: Some(this_mac.clone()),
        })
        .await
        .unwrap();
    assert_eq!(check.corrupt_copies, 1, "{check:?}");
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    backend
        .dispatch(VerifyVersion {
            version_id: second.clone(),
        })
        .await
        .unwrap();
    copy_of(&backend, &plan, &second, &this_mac, "available").await;
    let check = backend
        .dispatch(CheckRepositories::default())
        .await
        .unwrap();
    assert_eq!(
        (check.damaged_packs, check.lost_chunks),
        (0, 0),
        "{check:?}"
    );

    // 4. The restore drill of the second version reads its sample from the chunks.
    let drill = backend
        .dispatch(StartDrill {
            version_id: second.clone(),
        })
        .await
        .unwrap();
    let done = eventually("the drill", 60, || async {
        backend
            .ask(ListDrills {
                plan_id: None,
                version_id: Some(second.clone()),
                page: 0,
                page_size: None,
            })
            .await
            .unwrap()
            .items
            .into_iter()
            .find(|d| d.id == drill)
    })
    .await;
    assert_eq!(
        (done.outcome.as_str(), done.method.as_str()),
        ("passed", "fileSample"),
        "{done:?}"
    );
    assert!(done.checked >= 4 && !done.reduced, "{done:?}");
    backend.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_arka_recovers_an_encrypted_repository_and_keeps_deduplicating() {
    use arka_application::storage::commands::{
        EnableDestinationEncryption, LockDestination, OpenRecoverySource,
    };
    use arka_application::storage::queries::PrepareDestinationEncryption;
    use secrecy::SecretString;

    const PASSWORD: &str = "Tr3s-Tigres-Tristes-2026";
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    std::fs::create_dir_all(site.join("docs")).unwrap();
    std::fs::write(site.join("big.bin"), noise(5, 5 * 1024 * 1024)).unwrap();
    std::fs::write(site.join("docs/a.bin"), noise(6, 700_000)).unwrap();
    std::fs::write(site.join("index.html"), "<h1>hola</h1>").unwrap();
    for f in files_under(&site) {
        age(&f, 30);
    }
    let repository = dir.path().join("ArkaBackups");
    let this_mac = THIS_MAC_DESTINATION.to_string();

    // The first Arka: *Este Mac* encrypts; two copies, locked.
    let first = dir.path().join("arka-1");
    let backend = start(&first, &repository, Arc::new(StaticVolumeWatcher::new())).await;
    let sheet = backend.ask(PrepareDestinationEncryption).await.unwrap();
    backend
        .dispatch(EnableDestinationEncryption {
            destination_id: this_mac.clone(),
            password: SecretString::from(PASSWORD),
            recovery_key: SecretString::from(sheet.words.join(" ")),
            remember: false,
            previous_password: None,
        })
        .await
        .unwrap();
    backend
        .dispatch(LockDestination {
            destination_id: this_mac.clone(),
        })
        .await
        .unwrap();
    let plan = dedup_plan(&backend, &site).await;
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    eventually("two versions", 20, || async {
        (versions(&backend, &plan).await.len() == 2).then_some(())
    })
    .await;
    backend.shutdown().await;
    let pack_count = packs(&repository).len();
    let key_file = repository.join(".arka/dedup/key.age");
    assert!(key_file.is_file());

    // Another Arka: empty keychain, empty cache, the same folder.
    let second = dir.path().join("arka-2");
    let backend = start(&second, &repository, Arc::new(StaticVolumeWatcher::new())).await;
    backend
        .dispatch(OpenRecoverySource {
            destination_id: Some(this_mac.clone()),
            volume_uuid: None,
            root: None,
            kind: None,
            password: Some(SecretString::from(PASSWORD)),
            recovery_key: None,
            remember: false,
        })
        .await
        .unwrap();
    let plan = dedup_plan(&backend, &site).await;
    let rebuilt = backend.dispatch(RebuildCatalog).await.unwrap();
    assert_eq!(rebuilt.added, 2, "{rebuilt:?}");
    eventually("the recovered versions", 20, || async {
        (versions(&backend, &plan).await.len() == 2).then_some(())
    })
    .await;

    // Its next copy deduplicates against what is there: nothing read, nothing uploaded.
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let v = eventually("the third version", 20, || async {
        let v = versions(&backend, &plan).await;
        (v.len() == 3).then_some(v)
    })
    .await;
    assert_eq!(packs(&repository).len(), pack_count, "no new pack");
    let third = v.last().unwrap();
    assert!(repository.join(format!("{}.age", third.file)).is_file());
    backend.shutdown().await;
    let stats = dedup_stats(&second.join("arka.db"), &third.id);
    assert_eq!(stats["files_read"], 0, "{stats}");
    assert_eq!(stats["chunks_new"], 0, "{stats}");
    assert_eq!(stats["files_reused"], 3, "{stats}");
}
