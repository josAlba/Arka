//! End-to-end test of the cloud destinations (RF-36) through the composition
//! root, against MinIO in Docker (credentials generated for the run):
//!
//! 1. "Probar" a draft and a stored S3 destination (credentials, bucket, write + delete).
//! 2. A run delivers its copy to MinIO; the object is there with its `.sha256`.
//! 3. MinIO stopped: the next run succeeds and its copy stays pending; started again, the
//!    synchronizer delivers it ("Entregar ahora").
//! 4. A restore reads the version from MinIO (deleted from *Este Mac* first).
//! 5. MinIO as the **primary** of another plan: nothing is kept on this computer.
//! 6. An encrypted S3 destination: the copy is `.zip.age`, restored once unlocked.
//! 7. A transfer of a pen drive to MinIO copies every version.
//!
//! `cargo test -p arka-app --test cloud_destinations_e2e -- --ignored`

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::RecordingEmitter;
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{
    AccessInput, RetentionInput, ScheduleInput, SourceInput, TargetInput, TargetRoleInput,
};
use arka_application::commands::restore_inputs::{RestoreItemInput, RestoreTargetInput};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow, StartRestore};
use arka_application::dto::{
    AccessKindDto, ConflictPolicyDto, RestoreStateDto, RunStateDto, VersionDto,
};
use arka_application::ports::PageRequest;
use arka_application::queries::{GetRestoreDetail, GetRunDetail, ListVersions, VersionFilterInput};
use arka_application::storage::commands::{
    AddDestination, ChangePlanTargets, DeliverPendingCopies, DestinationDraftInput,
    EnableDestinationEncryption, TestDestination, TransferDestination, UnlockDestination,
};
use arka_application::storage::dto::{
    DestinationKindDto, DestinationLocationInput, S3ProviderDto, TransferModeDto, TransferStateDto,
};
use arka_application::storage::ports::VolumeKind;
use arka_application::storage::queries::{
    GetDestinationTransfer, ListDestinations, PrepareDestinationEncryption,
};
use arka_domain::storage::THIS_MAC_DESTINATION;
use arka_engines::cloud::http::{HttpClient, Origin};
use arka_engines::cloud::s3::{S3Client, S3Config};
use arka_engines::cloud::sigv4::Credentials;
use arka_infrastructure::destinations::StaticVolumeWatcher;
use arka_infrastructure::secrets::MemorySecretStore;
use secrecy::SecretString;
use testcontainers::core::IntoContainerPort;
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio_util::sync::CancellationToken;

/// MinIO stopped publishing its community image on Docker Hub (`minio/minio` cannot be
/// pulled any more); Chainguard builds the same server (arm64 and amd64, no login).
const MINIO_IMAGE: &str = "cgr.dev/chainguard/minio";

const USER: &str = "arka-e2e";
const BUCKET: &str = "arka-e2e";
const USB_UUID: &str = "C10UD-0001";
const PASSWORD: &str = "Nubes-Altas-Sobre-Arka-2026";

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
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

fn secret(v: &str) -> SecretString {
    SecretString::from(v.to_owned())
}

/// A free TCP port of this computer (MinIO keeps it across a stop and a start).
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

async fn minio(port: u16, password: &str) -> ContainerAsync<GenericImage> {
    GenericImage::new(MINIO_IMAGE, "latest")
        .with_mapped_port(port, 9000.tcp())
        .with_env_var("MINIO_ROOT_USER", USER)
        .with_env_var("MINIO_ROOT_PASSWORD", password)
        .with_cmd(["server", "/tmp/minio-data"])
        .with_startup_timeout(Duration::from_secs(180))
        .start()
        .await
        .expect("start minio")
}

fn client(port: u16, password: &str) -> S3Client {
    S3Client::new(
        HttpClient::new(),
        S3Config {
            endpoint: Origin {
                tls: false,
                host: "127.0.0.1".into(),
                port,
            },
            base_path: String::new(),
            bucket: BUCKET.into(),
            path_style: true,
            credentials: Credentials {
                access_key: USER.into(),
                secret_key: secret(password),
                region: "us-east-1".into(),
            },
        },
    )
}

async fn objects(client: &S3Client, prefix: &str) -> Vec<String> {
    client
        .list(prefix, None, &CancellationToken::new())
        .await
        .unwrap()
        .objects
        .into_iter()
        .map(|o| o.key)
        .collect()
}

fn s3(port: u16, prefix: &str, password: &str) -> DestinationLocationInput {
    DestinationLocationInput::S3 {
        provider: S3ProviderDto::Minio,
        endpoint: Some(format!("http://127.0.0.1:{port}")),
        region: "us-east-1".into(),
        bucket: BUCKET.into(),
        prefix: prefix.into(),
        path_style: true,
        access_key: USER.into(),
        secret_key: Some(secret(password)),
    }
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

async fn files_plan(backend: &Backend, server: &str, name: &str, root: &Path) -> String {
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
                volume: None,
                respect_arkaignore: true,
                respect_gitignore: false,
                docker_volume: None,
            },
            schedule: ScheduleInput::Manual,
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

async fn targets(backend: &Backend, plan: &str, primary: &str, copies: &[&str]) {
    let mut list = vec![TargetInput {
        destination_id: primary.to_owned(),
        role: TargetRoleInput::Primary,
        retention: None,
    }];
    list.extend(copies.iter().map(|c| TargetInput {
        destination_id: (*c).to_owned(),
        role: TargetRoleInput::Copy,
        retention: None,
    }));
    backend
        .dispatch(ChangePlanTargets {
            plan_id: plan.to_owned(),
            targets: list,
        })
        .await
        .unwrap();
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
    eventually("the run to finish", 180, || async {
        let d = backend
            .ask(GetRunDetail {
                run_id: run.clone(),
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

async fn restore(backend: &Backend, version: &str, target: &Path) -> RestoreStateDto {
    let restore = backend
        .dispatch(StartRestore {
            items: vec![RestoreItemInput {
                version_id: version.to_owned(),
                target: RestoreTargetInput::LocalFolder {
                    path: s(target),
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
    eventually("the restore to finish", 120, || async {
        let d = backend
            .ask(GetRestoreDetail {
                restore_id: restore.clone(),
            })
            .await
            .unwrap();
        let done = !matches!(
            d.summary.state,
            RestoreStateDto::Queued | RestoreStateDto::Running
        );
        if done && d.summary.state != RestoreStateDto::Succeeded {
            eprintln!("restore detail: {d:#?}");
        }
        done.then_some(d.summary.state)
    })
    .await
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

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "requires Docker (cgr.dev/chainguard/minio)"]
async fn cloud_copies_pending_restore_primary_encryption_and_transfer() {
    let password = format!("Arka-{}", uuid_like());
    let port = free_port();
    let container = minio(port, &password).await;
    let admin = client(port, &password);
    let cancel = CancellationToken::new();
    eventually("minio", 90, || async {
        admin.create_bucket(&cancel).await.ok()
    })
    .await;

    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    std::fs::create_dir_all(site.join("css")).unwrap();
    std::fs::write(site.join("index.html"), "<h1>hola nube</h1>").unwrap();
    std::fs::write(site.join("css/app.css"), "body{}").unwrap();
    let watcher = Arc::new(StaticVolumeWatcher::new());
    let mount = dir.path().join("Volumes/PENDRIVE");
    std::fs::create_dir_all(&mount).unwrap();
    watcher.mount(
        StaticVolumeWatcher::volume(USB_UUID, "PENDRIVE", &mount, VolumeKind::Removable).unwrap(),
    );
    let backend = start(dir.path(), watcher.clone()).await;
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
    let plan = files_plan(&backend, &server, "site", &site).await;

    // 1. "Probar": the draft of the wizard, then the stored destination.
    let draft = backend
        .dispatch(TestDestination {
            destination_id: None,
            draft: Some(DestinationDraftInput {
                kind: DestinationKindDto::S3Compatible,
                location: s3(port, "arka", &password),
            }),
            measure: false,
        })
        .await
        .unwrap();
    assert!(draft.ok, "{draft:?}");
    let wrong = backend
        .dispatch(TestDestination {
            destination_id: None,
            draft: Some(DestinationDraftInput {
                kind: DestinationKindDto::S3Compatible,
                location: s3(port, "arka", "not-the-password"),
            }),
            measure: false,
        })
        .await
        .unwrap();
    assert!(!wrong.ok);
    assert_eq!(wrong.code.as_deref(), Some("AccessDenied"));
    let cloud = backend
        .dispatch(AddDestination {
            name: "MinIO · copias".into(),
            kind: DestinationKindDto::S3Compatible,
            location: s3(port, "arka", &password),
        })
        .await
        .unwrap();
    let tested = backend
        .dispatch(TestDestination {
            destination_id: Some(cloud.clone()),
            draft: None,
            measure: true,
        })
        .await
        .unwrap();
    assert!(tested.ok, "{tested:?}");
    assert!(tested.write_bps.is_some(), "the quick measure ran");
    assert!(
        objects(&admin, "arka/.arka/probe/").await.is_empty(),
        "the probes were deleted"
    );

    // 2. A run delivers its copy to MinIO.
    targets(
        &backend,
        &plan,
        &THIS_MAC_DESTINATION.to_string(),
        &[&cloud],
    )
    .await;
    assert_eq!(run_to_end(&backend, &plan).await, RunStateDto::Succeeded);
    let first = eventually("the copy in the registry", 20, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| copy_state(v, &cloud).as_deref() == Some("available"))
    })
    .await;
    let keys = objects(&admin, "arka/").await;
    assert!(keys.iter().any(|k| k.ends_with(".zip")), "{keys:?}");
    assert!(keys.iter().any(|k| k.ends_with(".zip.sha256")), "{keys:?}");
    assert!(
        keys.contains(&"arka/.arka-repository.json".to_owned()),
        "{keys:?}"
    );

    // 3. MinIO down: the run succeeds and the copy waits; back up, it is delivered.
    container.stop().await.unwrap();
    std::fs::write(site.join("index.html"), "<h1>adiós nube</h1>").unwrap();
    assert_eq!(run_to_end(&backend, &plan).await, RunStateDto::Succeeded);
    let pending = eventually("a pending copy", 20, || async {
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| copy_state(v, &cloud).as_deref() == Some("pending"))
    })
    .await;
    container.start().await.unwrap();
    eventually("minio back", 90, || async {
        admin.head_bucket(&cancel).await.ok()
    })
    .await;
    eventually("the pending copy to be delivered", 120, || async {
        let _ = backend
            .dispatch(DeliverPendingCopies {
                destination_id: Some(cloud.clone()),
            })
            .await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        versions(&backend, &plan)
            .await
            .into_iter()
            .find(|v| v.id == pending.id)
            .filter(|v| copy_state(v, &cloud).as_deref() == Some("available"))
    })
    .await;

    // 4. Restore read from MinIO: the version is gone from Este Mac.
    for zip in files_under(&dir.path().join("ArkaBackups")) {
        if zip.file_name() == Path::new(&pending.file).file_name() {
            std::fs::remove_file(zip).unwrap();
        }
    }
    let target = dir.path().join("restored");
    assert_eq!(
        restore(&backend, &pending.id, &target).await,
        RestoreStateDto::Succeeded
    );
    assert_eq!(
        std::fs::read_to_string(target.join("index.html")).unwrap(),
        "<h1>adiós nube</h1>",
        "read from MinIO"
    );
    let _ = first;

    // 5. MinIO as the primary of another plan: nothing stays on this computer.
    let primary = backend
        .dispatch(AddDestination {
            name: "MinIO · principal".into(),
            kind: DestinationKindDto::S3Compatible,
            location: s3(port, "principal", &password),
        })
        .await
        .unwrap();
    let docs = dir.path().join("docs");
    std::fs::create_dir_all(&docs).unwrap();
    std::fs::write(docs.join("a.txt"), "documento").unwrap();
    let docs_plan = files_plan(&backend, &server, "docs", &docs).await;
    targets(&backend, &docs_plan, &primary, &[]).await;
    assert_eq!(
        run_to_end(&backend, &docs_plan).await,
        RunStateDto::Succeeded
    );
    assert!(
        objects(&admin, "principal/")
            .await
            .iter()
            .any(|k| k.ends_with(".zip"))
    );
    let local_docs: Vec<_> = files_under(&dir.path().join("ArkaBackups"))
        .into_iter()
        .filter(|p| s(p).contains("docs"))
        .filter(|p| s(p).ends_with(".zip"))
        .collect();
    assert!(local_docs.is_empty(), "{local_docs:?}");

    // 6. An encrypted S3 destination: `.zip.age`, restored once unlocked.
    let sealed = backend
        .dispatch(AddDestination {
            name: "MinIO · cifrado".into(),
            kind: DestinationKindDto::S3Compatible,
            location: s3(port, "cifrado", &password),
        })
        .await
        .unwrap();
    let sheet = backend.ask(PrepareDestinationEncryption).await.unwrap();
    backend
        .dispatch(EnableDestinationEncryption {
            destination_id: sealed.clone(),
            password: secret(PASSWORD),
            recovery_key: secret(&sheet.words.join(" ")),
            remember: false,
            previous_password: None,
        })
        .await
        .unwrap();
    let keys = objects(&admin, "cifrado/.arka/keys/").await;
    assert!(keys.iter().any(|k| k.ends_with("identity.age")), "{keys:?}");
    targets(&backend, &docs_plan, &sealed, &[]).await;
    assert_eq!(
        run_to_end(&backend, &docs_plan).await,
        RunStateDto::Succeeded
    );
    let sealed_keys = objects(&admin, "cifrado/").await;
    let age = sealed_keys
        .iter()
        .find(|k| k.ends_with(".zip.age"))
        .unwrap_or_else(|| panic!("{sealed_keys:?}"))
        .clone();
    assert!(
        !sealed_keys.iter().any(|k| k.ends_with(".zip")),
        "no clear copy"
    );
    let bytes = admin
        .get_bytes(&age, 1 << 24, &cancel)
        .await
        .unwrap()
        .unwrap();
    assert!(bytes.starts_with(b"age-encryption.org/v1"));
    let sealed_version = eventually("the encrypted version", 20, || async {
        versions(&backend, &docs_plan)
            .await
            .into_iter()
            .find(|v| copy_state(v, &sealed).as_deref() == Some("available"))
    })
    .await;
    backend
        .dispatch(UnlockDestination {
            destination_id: sealed.clone(),
            password: Some(secret(PASSWORD)),
            recovery_key: None,
            remember: false,
        })
        .await
        .unwrap();
    let target = dir.path().join("restored-docs");
    assert_eq!(
        restore(&backend, &sealed_version.id, &target).await,
        RestoreStateDto::Succeeded
    );
    assert_eq!(
        std::fs::read_to_string(target.join("a.txt")).unwrap(),
        "documento"
    );

    // 7. A pen drive transferred to MinIO: every version is copied.
    let usb = backend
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
    targets(&backend, &plan, &usb, &[]).await;
    assert_eq!(run_to_end(&backend, &plan).await, RunStateDto::Succeeded);
    let moved_to = backend
        .dispatch(AddDestination {
            name: "MinIO · nuevo".into(),
            kind: DestinationKindDto::S3Compatible,
            location: s3(port, "nuevo", &password),
        })
        .await
        .unwrap();
    let transfer = backend
        .dispatch(TransferDestination {
            from_id: usb.clone(),
            to_id: moved_to.clone(),
            mode: TransferModeDto::Copy,
            plan_ids: None,
            retarget_plans: false,
            remove_source: false,
            allow_decrypt: false,
        })
        .await
        .unwrap();
    let state = eventually("the transfer", 180, || async {
        let t = backend
            .ask(GetDestinationTransfer {
                transfer_id: transfer.clone(),
            })
            .await
            .unwrap();
        (!matches!(
            t.state,
            TransferStateDto::Queued
                | TransferStateDto::Copying
                | TransferStateDto::Retargeting
                | TransferStateDto::Cleaning
        ))
        .then_some(t.state)
    })
    .await;
    assert_eq!(state, TransferStateDto::Succeeded);
    let usb_zips = files_under(&mount.join("Arka"))
        .into_iter()
        .filter(|p| s(p).ends_with(".zip"))
        .count();
    let moved = objects(&admin, "nuevo/")
        .await
        .into_iter()
        .filter(|k| k.ends_with(".zip"))
        .count();
    assert!(usb_zips >= 1);
    assert_eq!(
        moved, usb_zips,
        "every version of the pen drive is in MinIO"
    );
    let list = backend.ask(ListDestinations {}).await.unwrap();
    let dto = list.iter().find(|d| d.id == moved_to).unwrap();
    assert_eq!(dto.versions as usize, usb_zips);

    // Nothing left in the staging area.
    let staging = files_under(&dir.path().join("staging"));
    assert!(
        staging
            .iter()
            .all(|p| !s(p).ends_with(".zip") && !s(p).ends_with(".age")),
        "{staging:?}"
    );
    backend.shutdown().await;
    drop(container);
}

/// A random-looking suffix for the generated password (no RNG dependency).
fn uuid_like() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{nanos:x}{:x}", std::process::id())
}
