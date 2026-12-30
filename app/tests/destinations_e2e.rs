//! End-to-end test of the destinations (ADR-011) through the composition root: a backup to
//! *Este Mac* and to a pen drive (a temporary folder behind a `StaticVolumeWatcher`), the pen
//! drive unplugged (the copy stays pending, the run succeeds), plugged in again (the
//! synchronizer delivers the copy), a restore read from the copy, «Al conectarlo» firing once
//! within its minimum interval, and a source volume that is absent (`Skipped`). An ignored
//! variant adds an SFTP destination in Docker.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::RecordingEmitter;
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{
    AccessInput, RetentionInput, ScheduleInput, SourceInput, TargetInput, TargetRoleInput,
    VolumeRefInput,
};
use arka_application::commands::restore_inputs::{RestoreItemInput, RestoreTargetInput};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow, StartRestore};
use arka_application::dto::{
    AccessKindDto, ConflictPolicyDto, RestoreStateDto, RunStateDto, VersionDto,
};
use arka_application::ops::commands::VerifyVersion;
use arka_application::ports::PageRequest;
use arka_application::queries::{GetRestoreDetail, GetRunDetail, ListVersions, VersionFilterInput};
use arka_application::storage::commands::{AddDestination, ChangePlanTargets, RepairVersion};
use arka_application::storage::dto::{DestinationKindDto, DestinationLocationInput};
use arka_application::storage::ports::VolumeKind;
use arka_application::storage::queries::ListDestinations;
use arka_domain::storage::{THIS_MAC_DESTINATION, VolumeUuid};
use arka_infrastructure::destinations::StaticVolumeWatcher;
use arka_infrastructure::secrets::MemorySecretStore;

const USB_UUID: &str = "1234-ABCD";
const PHOTOS_UUID: &str = "F0705-0001";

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

fn usb(watcher: &StaticVolumeWatcher, uuid: &str, name: &str, mount: &Path) {
    std::fs::create_dir_all(mount).unwrap();
    watcher.mount(StaticVolumeWatcher::volume(uuid, name, mount, VolumeKind::Removable).unwrap());
}

async fn start(dir: &Path, watcher: Arc<StaticVolumeWatcher>) -> Backend {
    let mut config = BackendConfig::in_dir(
        dir,
        Arc::new(MemorySecretStore::new()),
        Arc::new(RecordingEmitter::new()),
    );
    config.volumes = Some(watcher);
    Backend::start(config).await.unwrap()
}

async fn local_server(backend: &Backend) -> String {
    backend
        .dispatch(RegisterServer {
            name: "este-mac".into(),
            host: "localhost".into(),
            tags: vec![],
            group_id: None,
            accesses: vec![AccessInput::Local { folder: None }],
        })
        .await
        .unwrap()
        .to_string()
}

async fn files_plan(
    backend: &Backend,
    server: &str,
    name: &str,
    root: &Path,
    volume: Option<VolumeRefInput>,
    schedule: ScheduleInput,
) -> String {
    backend
        .dispatch(CreatePlan {
            server_id: server.to_owned(),
            name: name.into(),
            source: SourceInput::Files {
                access: AccessKindDto::Local,
                root: s(root),
                include: vec![],
                exclude: vec![],
                follow_symlinks: false,
                preserve_metadata: true,
                volume,
                respect_arkaignore: true,
                respect_gitignore: false,
                docker_volume: None,
            },
            schedule,
            misfire: None,
            retention: RetentionInput {
                keep_last: Some(5),
                ..RetentionInput::default()
            },
            options: None,
            enabled: None,
        })
        .await
        .unwrap()
        .to_string()
}

async fn run_to_end(backend: &Backend, plan: &str) -> RunStateDto {
    let run = backend
        .dispatch(RunPlanNow {
            plan_id: plan.to_owned(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    finished(backend, &run).await
}

async fn finished(backend: &Backend, run: &str) -> RunStateDto {
    eventually("the run to finish", 60, || async {
        let d = backend
            .ask(GetRunDetail {
                run_id: run.to_owned(),
            })
            .await
            .unwrap();
        matches!(
            d.state,
            RunStateDto::Succeeded
                | RunStateDto::Failed
                | RunStateDto::Cancelled
                | RunStateDto::Skipped
        )
        .then_some(d.state)
    })
    .await
}

async fn versions(backend: &Backend, plan: &str) -> Vec<VersionDto> {
    backend
        .ask(ListVersions {
            filter: VersionFilterInput {
                plan_id: Some(plan.to_owned()),
                ..VersionFilterInput::default()
            },
            page: PageRequest::default(),
        })
        .await
        .unwrap()
        .items
}

fn copy_state(v: &VersionDto, destination: &str) -> Option<String> {
    v.copies
        .iter()
        .find(|c| c.destination_id == destination)
        .map(|c| c.state.clone())
}

fn zips(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "zip") {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, &mut out);
    out
}

/// "Reparar" (SDD §10.8): the copy of *Este Mac* deleted by hand comes back from the pen
/// drive, a damaged one on the pen drive from *Este Mac*, and a version lost in both is said
/// to be unrecoverable.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lost_or_damaged_copy_is_repaired_from_the_other_destination() {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<h1>hola</h1>").unwrap();
    let mount = dir.path().join("Volumes/PENDRIVE");
    let watcher = Arc::new(StaticVolumeWatcher::new());
    usb(&watcher, USB_UUID, "PENDRIVE", &mount);
    let backend = start(dir.path(), watcher.clone()).await;
    let server = local_server(&backend).await;
    let plan = files_plan(
        &backend,
        &server,
        "site",
        &site,
        None,
        ScheduleInput::Manual,
    )
    .await;
    let usb_id = backend
        .dispatch(AddDestination {
            name: "Pendrive azul".into(),
            kind: DestinationKindDto::UsbStick,
            location: DestinationLocationInput::Volume {
                volume_uuid: USB_UUID.into(),
                root: "Arka".into(),
                share: None,
            },
        })
        .await
        .unwrap();
    let this_mac = THIS_MAC_DESTINATION.to_string();
    let target = |id: &str, role| TargetInput {
        destination_id: id.to_owned(),
        role,
        retention: None,
    };
    backend
        .dispatch(ChangePlanTargets {
            plan_id: plan.clone(),
            targets: vec![
                target(&this_mac, TargetRoleInput::Primary),
                target(&usb_id, TargetRoleInput::Copy),
            ],
        })
        .await
        .unwrap();
    assert_eq!(run_to_end(&backend, &plan).await, RunStateDto::Succeeded);
    let id = eventually("the version in the registry", 10, || async {
        versions(&backend, &plan).await.pop().map(|v| v.id)
    })
    .await;
    let mac_zip = zips(&dir.path().join("ArkaBackups")).pop().unwrap();
    let usb_zip = zips(&mount.join("Arka")).pop().unwrap();
    let sound = std::fs::read(&mac_zip).unwrap();
    let verify = || async {
        backend
            .dispatch(VerifyVersion {
                version_id: id.clone(),
            })
            .await
            .unwrap()
    };
    let repair = || async {
        backend
            .dispatch(RepairVersion {
                version_id: id.clone(),
            })
            .await
            .unwrap()
    };
    // The stored state, not the registry: that one is a projection and may still show the
    // copies as they were before the check.
    let healthy = |what: &'static str| {
        let db = dir.path().join("arka.db");
        async move {
            eventually(what, 30, || async {
                let conn = rusqlite::Connection::open(&db).unwrap();
                let states: Vec<String> = conn
                    .prepare("SELECT state FROM version_copies")
                    .unwrap()
                    .query_map([], |r| r.get(0))
                    .unwrap()
                    .collect::<Result<_, _>>()
                    .unwrap();
                (states == ["available", "available"]).then_some(())
            })
            .await;
        }
    };

    // 1. Missing in the primary.
    std::fs::remove_file(&mac_zip).unwrap();
    verify().await;
    assert_eq!(repair().await.queued.len(), 1);
    healthy("the primary to be repaired").await;
    assert_eq!(std::fs::read(&mac_zip).unwrap(), sound);

    // 2. Damaged on the pen drive.
    std::fs::write(&usb_zip, b"rotten").unwrap();
    verify().await;
    assert_eq!(repair().await.queued, vec!["Pendrive azul".to_owned()]);
    healthy("the pen drive to be repaired").await;
    assert_eq!(std::fs::read(&usb_zip).unwrap(), sound);

    // 3. Lost in both.
    std::fs::remove_file(&mac_zip).unwrap();
    std::fs::remove_file(&usb_zip).unwrap();
    verify().await;
    let out = repair().await;
    assert!(out.unrecoverable, "{out:?}");
    assert!(zips(&mount.join("Arka")).is_empty());
    backend.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn backup_to_this_mac_and_a_pen_drive_unplug_plug_and_restore_from_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    std::fs::create_dir_all(site.join("css")).unwrap();
    std::fs::write(site.join("index.html"), "<h1>hola</h1>").unwrap();
    std::fs::write(site.join("css/app.css"), "body{}").unwrap();
    let mount = dir.path().join("Volumes/PENDRIVE");
    let watcher = Arc::new(StaticVolumeWatcher::new());
    usb(&watcher, USB_UUID, "PENDRIVE", &mount);
    let backend = start(dir.path(), watcher.clone()).await;
    let server = local_server(&backend).await;
    let plan = files_plan(
        &backend,
        &server,
        "site",
        &site,
        None,
        ScheduleInput::Manual,
    )
    .await;

    let usb_id = backend
        .dispatch(AddDestination {
            name: "Pendrive azul".into(),
            kind: DestinationKindDto::UsbStick,
            location: DestinationLocationInput::Volume {
                volume_uuid: USB_UUID.into(),
                root: "Arka".into(),
                share: None,
            },
        })
        .await
        .unwrap();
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
                    destination_id: usb_id.clone(),
                    role: TargetRoleInput::Copy,
                    retention: None,
                },
            ],
        })
        .await
        .unwrap();

    // 1. Both destinations receive the version.
    assert_eq!(run_to_end(&backend, &plan).await, RunStateDto::Succeeded);
    assert_eq!(
        zips(&mount.join("Arka")).len(),
        1,
        "the pen drive has the copy"
    );
    assert_eq!(zips(&dir.path().join("ArkaBackups")).len(), 1);
    let first = eventually("the copies in the registry", 10, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| copy_state(v, &usb_id).as_deref() == Some("available"))
    })
    .await;
    assert_eq!(
        copy_state(&first, &THIS_MAC_DESTINATION.to_string()).as_deref(),
        Some("available")
    );

    // 2. Unplugged: the next run succeeds and its copy waits.
    watcher.unmount(&VolumeUuid::new(USB_UUID).unwrap());
    eventually("the pen drive to be offline", 10, || async {
        let list = backend.ask(ListDestinations {}).await.unwrap();
        list.iter()
            .find(|d| d.id == usb_id)
            .filter(|d| !d.mounted)
            .map(|_| ())
    })
    .await;
    std::fs::write(site.join("index.html"), "<h1>adiós</h1>").unwrap();
    assert_eq!(run_to_end(&backend, &plan).await, RunStateDto::Succeeded);
    let pending = eventually("a pending copy", 10, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| copy_state(v, &usb_id).as_deref() == Some("pending"))
    })
    .await;
    // `rm_destinations` is projected asynchronously from the outbox: wait for its count.
    eventually("the destination to count its pending copy", 10, || async {
        let list = backend.ask(ListDestinations {}).await.unwrap();
        list.iter()
            .find(|d| d.id == usb_id)
            .filter(|d| d.pending == 1)
            .map(|_| ())
    })
    .await;

    // 3. Plugged in again: the synchronizer delivers it from Este Mac.
    usb(&watcher, USB_UUID, "PENDRIVE", &mount);
    eventually("the pending copy to be delivered", 30, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| v.id == pending.id)
            .filter(|v| copy_state(v, &usb_id).as_deref() == Some("available"))
    })
    .await;
    assert_eq!(zips(&mount.join("Arka")).len(), 2);

    // 4. Restore read from the copy: the version is gone from Este Mac.
    for zip in zips(&dir.path().join("ArkaBackups")) {
        if zip.file_name() == Path::new(&pending.file).file_name() {
            std::fs::remove_file(zip).unwrap();
        }
    }
    let target = dir.path().join("restored");
    let restore = backend
        .dispatch(StartRestore {
            items: vec![RestoreItemInput {
                version_id: pending.id.clone(),
                target: RestoreTargetInput::LocalFolder {
                    path: s(&target),
                    conflict: ConflictPolicyDto::Overwrite,
                    subset: vec![],
                },
            }],
            point_in_time: None,
            safety_backup: false,
        })
        .await
        .unwrap()
        .to_string();
    let state = eventually("the restore to finish", 60, || async {
        let d = backend
            .ask(GetRestoreDetail {
                restore_id: restore.clone(),
            })
            .await
            .unwrap();
        (!matches!(
            d.summary.state,
            RestoreStateDto::Queued | RestoreStateDto::Running
        ))
        .then_some(d.summary.state)
    })
    .await;
    assert_eq!(state, RestoreStateDto::Succeeded);
    let restored = std::fs::read_to_string(target.join("index.html")).unwrap();
    assert_eq!(restored, "<h1>adiós</h1>", "read from the pen drive");

    // Nothing left in the staging area.
    let staging = dir.path().join("staging");
    assert!(zips(&staging).is_empty());
    backend.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn removable_sources_skip_when_absent_and_copy_once_when_connected() {
    let dir = tempfile::tempdir().unwrap();
    let mount = dir.path().join("Volumes/FOTOS");
    std::fs::create_dir_all(mount.join("Fotos")).unwrap();
    std::fs::write(mount.join("Fotos/a.jpg"), vec![7u8; 4096]).unwrap();
    let watcher = Arc::new(StaticVolumeWatcher::new());
    let backend = start(dir.path(), watcher.clone()).await;
    let server = local_server(&backend).await;
    let volume = VolumeRefInput {
        uuid: PHOTOS_UUID.into(),
        relative_root: "Fotos".into(),
        label: "Pendrive fotos".into(),
    };
    let plan = files_plan(
        &backend,
        &server,
        "fotos",
        &mount.join("Fotos"),
        Some(volume),
        ScheduleInput::WhenConnected {
            min_interval_secs: Some(12 * 3600),
        },
    )
    .await;

    // Not connected: "Copiar ahora" is skipped, not failed.
    assert_eq!(run_to_end(&backend, &plan).await, RunStateDto::Skipped);
    assert!(versions(&backend, &plan).await.is_empty());

    // Plugged in: after the settle delay it copies once…
    usb(&watcher, PHOTOS_UUID, "FOTOS", &mount);
    eventually("the «Al conectarlo» copy", 40, || async {
        versions(&backend, &plan).await.first().map(|_| ())
    })
    .await;
    // …and plugging it in again within 12 h does not copy again.
    watcher.unmount(&VolumeUuid::new(PHOTOS_UUID).unwrap());
    tokio::time::sleep(Duration::from_millis(300)).await;
    usb(&watcher, PHOTOS_UUID, "FOTOS", &mount);
    tokio::time::sleep(Duration::from_secs(13)).await;
    assert_eq!(versions(&backend, &plan).await.len(), 1);
    backend.shutdown().await;
}
