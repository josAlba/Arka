//! End-to-end test of the copies of the incremental deduplicated versions between
//! destinations (ADR-013 §6, issue #35) through the composition root, on volumes of this
//! computer: a run copies its version to a pen drive in the same run; with the pen drive
//! unplugged the copy waits and, plugged in again, the synchronizer delivers it sending
//! only the chunks it lacks (one or two of a big file changed in the middle); a transfer
//! moves the pen drive to another disk (the packs travel, the trees leave the pen drive
//! only once verified in the disk); and "Exportar como zip" writes a version that any zip
//! tool opens with the same files.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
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
use arka_application::ports::PageRequest;
use arka_application::queries::{GetRunDetail, ListVersions, VersionFilterInput};
use arka_application::storage::commands::{
    AddDestination, ChangePlanTargets, ExportVersionAsZip, TransferDestination,
};
use arka_application::storage::dto::{
    DestinationKindDto, DestinationLocationInput, TransferModeDto, TransferStateDto,
};
use arka_application::storage::ports::VolumeKind;
use arka_application::storage::queries::{GetDestinationTransfer, ListDestinations};
use arka_domain::storage::{THIS_MAC_DESTINATION, VolumeUuid};
use arka_infrastructure::destinations::StaticVolumeWatcher;
use arka_infrastructure::secrets::MemorySecretStore;
use sha2::Digest;

const USB_UUID: &str = "1234-ABCD";
const DISK_UUID: &str = "5678-EF01";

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

fn sha(bytes: &[u8]) -> String {
    arka_dedup::hex::encode(&sha2::Sha256::digest(bytes))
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

fn tree_hashes(root: &Path) -> BTreeMap<String, String> {
    files_under(root)
        .into_iter()
        .map(|p| {
            let rel = p
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .replace('\\', "/");
            (rel, sha(&std::fs::read(&p).unwrap()))
        })
        .collect()
}

fn pack_bytes(root: &Path) -> u64 {
    files_under(&root.join(".arka/dedup/packs"))
        .iter()
        .map(|p| std::fs::metadata(p).unwrap().len())
        .sum()
}

fn trees(root: &Path) -> usize {
    files_under(root)
        .iter()
        .filter(|p| p.to_string_lossy().ends_with(".tree.zst"))
        .count()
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn dedup_copies_go_with_the_run_catch_up_move_and_export_as_zip() {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    std::fs::create_dir_all(site.join("docs")).unwrap();
    let big = site.join("big.bin");
    std::fs::write(&big, noise(3, 12 * 1024 * 1024)).unwrap();
    std::fs::write(site.join("index.html"), "<h1>hola</h1>").unwrap();
    std::fs::write(site.join("docs/a.bin"), noise(7, 600_000)).unwrap();
    for f in files_under(&site) {
        age(&f, 30);
    }
    let usb_mount = dir.path().join("Volumes/PENDRIVE");
    let disk_mount = dir.path().join("Volumes/DISCO");
    let watcher = Arc::new(StaticVolumeWatcher::new());
    mount(&watcher, USB_UUID, "PENDRIVE", &usb_mount);
    mount(&watcher, DISK_UUID, "DISCO", &disk_mount);
    let mut config = BackendConfig::in_dir(
        dir.path(),
        Arc::new(MemorySecretStore::new()),
        Arc::new(RecordingEmitter::new()),
    );
    config.volumes = Some(watcher.clone());
    let backend = Backend::start(config).await.unwrap();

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
    let plan = backend
        .dispatch(CreatePlan {
            server_id: server,
            name: "web".into(),
            source: SourceInput::Files {
                access: AccessKindDto::Local,
                root: s(&site),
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
        .to_string();
    let usb = add_volume(&backend, "Pendrive", USB_UUID, DestinationKindDto::UsbStick).await;
    let disk = add_volume(
        &backend,
        "Disco",
        DISK_UUID,
        DestinationKindDto::ExternalDisk,
    )
    .await;
    backend
        .dispatch(ChangePlanTargets {
            plan_id: plan.clone(),
            targets: vec![
                TargetInput {
                    destination_id: THIS_MAC_DESTINATION.to_string(),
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
    let usb_root = usb_mount.join("Arka");
    let disk_root = disk_mount.join("Arka");

    // 1. The copy goes with the run: the pen drive has its own repository and the tree.
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let first = eventually("the copy in the registry", 10, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| copy_state(v, &usb).as_deref() == Some("available"))
    })
    .await;
    assert_eq!(trees(&usb_root), 1);
    let full = pack_bytes(&usb_root);
    assert!(full > 10 * 1024 * 1024, "the whole version: {full}");

    // 2. Unplugged: the next run (a change in the middle of the big file) succeeds and
    // its copy waits.
    watcher.unmount(&VolumeUuid::new(USB_UUID).unwrap());
    eventually("the pen drive to be offline", 10, || async {
        let list = backend.ask(ListDestinations {}).await.unwrap();
        list.iter()
            .find(|d| d.id == usb)
            .filter(|d| !d.mounted)
            .map(|_| ())
    })
    .await;
    let mut bytes = std::fs::read(&big).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle..middle + 4].copy_from_slice(b"ARKA");
    std::fs::write(&big, bytes).unwrap();
    age(&big, 10);
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let second = eventually("a pending copy", 10, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| copy_state(v, &usb).as_deref() == Some("pending"))
    })
    .await;
    assert_ne!(second.id, first.id);

    // 3. Plugged in again: the synchronizer sends only what the pen drive lacks.
    mount(&watcher, USB_UUID, "PENDRIVE", &usb_mount);
    eventually("the pending copy to be delivered", 60, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| v.id == second.id)
            .filter(|v| copy_state(v, &usb).as_deref() == Some("available"))
    })
    .await;
    assert_eq!(trees(&usb_root), 2);
    let added = pack_bytes(&usb_root) - full;
    assert!(
        added > 0 && added < 4 * 1024 * 1024,
        "only the changed chunks travelled: {added} bytes"
    );

    // 4. Move the pen drive to the disk: both versions travel; the trees leave the pen
    // drive only once verified in the disk.
    let transfer = backend
        .dispatch(TransferDestination {
            from_id: usb.clone(),
            to_id: disk.clone(),
            mode: TransferModeDto::Move,
            plan_ids: None,
            retarget_plans: true,
            remove_source: false,
            allow_decrypt: false,
        })
        .await
        .unwrap();
    let done = eventually("the transfer to finish", 60, || async {
        let t = backend
            .ask(GetDestinationTransfer {
                transfer_id: transfer.clone(),
            })
            .await
            .unwrap();
        matches!(
            t.state,
            TransferStateDto::Succeeded | TransferStateDto::Failed | TransferStateDto::Cancelled
        )
        .then_some(t)
    })
    .await;
    assert_eq!(done.state, TransferStateDto::Succeeded, "{done:?}");
    assert_eq!(done.copied, 2, "{done:?}");
    assert_eq!(done.released, 2, "{done:?}");
    assert_eq!(trees(&disk_root), 2);
    assert_eq!(trees(&usb_root), 0, "the trees left the pen drive");
    // The transfer is done in the write side; the version list is a read model that the
    // projector updates a moment later.
    eventually(
        "the copies on the new disk in the version list",
        30,
        || async {
            versions(&backend, &plan)
                .await
                .iter()
                .all(|v| copy_state(v, &disk).as_deref() == Some("available"))
                .then_some(())
        },
    )
    .await;

    // 5. Exported as a zip that any tool opens with the same files.
    let out = dir.path().join("Exportado");
    std::fs::create_dir_all(&out).unwrap();
    let zip = backend
        .dispatch(ExportVersionAsZip {
            version_id: second.id.clone(),
            folder: s(&out),
        })
        .await
        .unwrap();
    assert_eq!(zip.files, 3);
    let path = PathBuf::from(&zip.path);
    assert!(path.is_file());
    assert_eq!(sha(&std::fs::read(&path).unwrap()), zip.sha256);
    if let Ok(status) = std::process::Command::new("unzip")
        .arg("-q")
        .arg(&path)
        .arg("-d")
        .arg(dir.path().join("unzipped"))
        .status()
    {
        assert!(status.success());
        assert_eq!(
            tree_hashes(&dir.path().join("unzipped/files")),
            tree_hashes(&site),
            "the files of the version"
        );
        assert!(dir.path().join("unzipped/manifest.json").is_file());
        assert!(dir.path().join("unzipped/.arka/index.sqlite").is_file());
    }
    backend.shutdown().await;
}
