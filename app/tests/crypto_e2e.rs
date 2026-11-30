//! End-to-end test of the encryption of a destination and of the recovery from the copies
//! (SDD §16.1, §16.2) through the composition root, with the real `age`:
//!
//! 1. A pen drive (a temporary folder behind a `StaticVolumeWatcher`) encrypts its copies:
//!    the run writes `.zip.age` with the public key only, the keys live in the pen drive.
//! 2. The verification checks the encrypted copy without the password.
//! 3. A restore of the encrypted version is refused while the pen drive is locked
//!    (`destination_locked`) and works once it is unlocked.
//! 4. No password, recovery key or identity is in `arka.db`, the logs or the staging area.
//! 5. On a new Arka (another folder), "Recuperar desde mis copias": the pen drive is found,
//!    opened with the password, its configuration imported **with** the password of the
//!    server, the registry rebuilt from its catalog and the version restored.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::RecordingEmitter;
use arka_app::snapshot_runtime::SnapshotTiming;
use arka_app::{Backend, BackendConfig};
use arka_application::AppError;
use arka_application::commands::inputs::{
    AccessInput, RetentionInput, ScheduleInput, SourceInput, TargetInput, TargetRoleInput,
};
use arka_application::commands::restore_inputs::{RestoreItemInput, RestoreTargetInput};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow, StartRestore};
use arka_application::dto::{
    AccessKindDto, ConflictPolicyDto, RestoreStateDto, RunStateDto, VersionDto,
};
use arka_application::ops::commands::{ImportConfig, RebuildCatalog, VerifyVersion};
use arka_application::ops::dto::ImportActionDto;
use arka_application::ports::PageRequest;
use arka_application::queries::{GetRestoreDetail, GetRunDetail, ListVersions, VersionFilterInput};
use arka_application::storage::commands::{
    AddDestination, ChangePlanTargets, EnableDestinationEncryption, LockDestination,
    OpenRecoverySource, UnlockDestination,
};
use arka_application::storage::dto::{DestinationKindDto, DestinationLocationInput};
use arka_application::storage::ports::VolumeKind;
use arka_application::storage::queries::{
    DetectRecoverySources, GetRecoverySnapshot, PrepareDestinationEncryption,
};
use arka_infrastructure::destinations::StaticVolumeWatcher;
use arka_infrastructure::secrets::MemorySecretStore;
use secrecy::SecretString;

const USB_UUID: &str = "C0FFEE-0001";
const PASSWORD: &str = "Tr3s-Tigres-Tristes-2026";
const DB_PASSWORD: &str = "contraseña-de-la-bd";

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

fn secret(v: &str) -> SecretString {
    SecretString::from(v.to_owned())
}

async fn start(dir: &Path, watcher: Arc<StaticVolumeWatcher>) -> Backend {
    let mut config = BackendConfig::in_dir(
        dir,
        Arc::new(MemorySecretStore::new()),
        Arc::new(RecordingEmitter::new()),
    );
    config.volumes = Some(watcher);
    config.snapshots = SnapshotTiming {
        first: Duration::from_millis(200),
        debounce: Duration::from_millis(200),
    };
    Backend::start(config).await.unwrap()
}

async fn finished_run(backend: &Backend, run: &str) -> RunStateDto {
    eventually("the run to finish", 60, || async {
        let d = backend
            .ask(GetRunDetail {
                run_id: run.to_owned(),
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

async fn versions(backend: &Backend) -> Vec<VersionDto> {
    backend
        .ask(ListVersions {
            filter: VersionFilterInput::default(),
            page: PageRequest::default(),
        })
        .await
        .unwrap()
        .items
}

async fn restore(
    backend: &Backend,
    version: &str,
    target: &Path,
) -> Result<RestoreStateDto, AppError> {
    let id = backend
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
        .await?
        .to_string();
    Ok(eventually("the restore to finish", 60, || async {
        let d = backend
            .ask(GetRestoreDetail {
                restore_id: id.clone(),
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
    .await)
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

fn contains(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn encrypted_pen_drive_restore_and_recovery_on_a_new_arka() {
    let dir = tempfile::tempdir().unwrap();
    let first = dir.path().join("arka-1");
    let site = dir.path().join("site");
    std::fs::create_dir_all(&site).unwrap();
    std::fs::write(site.join("index.html"), "<h1>secreto</h1>").unwrap();
    let mount = dir.path().join("Volumes/PENDRIVE");
    std::fs::create_dir_all(&mount).unwrap();
    let watcher = Arc::new(StaticVolumeWatcher::new());
    watcher.mount(
        StaticVolumeWatcher::volume(USB_UUID, "PENDRIVE", &mount, VolumeKind::Removable).unwrap(),
    );
    let backend = start(&first, watcher.clone()).await;

    // A server with a password (it must travel encrypted in the snapshot) and a local one.
    backend
        .dispatch(RegisterServer {
            name: "db-01".into(),
            host: "db.invalid".into(),
            tags: vec![],
            group_id: None,
            accesses: vec![AccessInput::Mysql {
                login_from: None,
                port: Some(3306),
                user: "backup".into(),
                password: Some(DB_PASSWORD.into()),
                tls: None,
                tunnel: None,
            }],
        })
        .await
        .unwrap();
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
            server_id: server.clone(),
            name: "site".into(),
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
                keep_last: Some(5),
                ..RetentionInput::default()
            },
            options: None,
            enabled: None,
        })
        .await
        .unwrap()
        .to_string();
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

    // 1. Encryption on: the recovery key comes from the sheet the wizard shows first.
    let sheet = backend.ask(PrepareDestinationEncryption).await.unwrap();
    assert_eq!(sheet.words.len(), 24);
    let words = sheet.words.join(" ");
    backend
        .dispatch(EnableDestinationEncryption {
            destination_id: usb.clone(),
            password: secret(PASSWORD),
            recovery_key: secret(&words),
            remember: false,
            previous_password: None,
        })
        .await
        .unwrap();
    let repo = mount.join("Arka");
    for file in ["identity.age", "identity.recovery.age", "recipients.txt"] {
        assert!(repo.join(".arka/keys").join(file).is_file(), "{file}");
    }
    backend
        .dispatch(ChangePlanTargets {
            plan_id: plan.clone(),
            targets: vec![TargetInput {
                destination_id: usb.clone(),
                role: TargetRoleInput::Primary,
                retention: None,
            }],
        })
        .await
        .unwrap();
    // Scheduled copies never need the password: lock it before the run.
    backend
        .dispatch(LockDestination {
            destination_id: usb.clone(),
        })
        .await
        .unwrap();
    let run = backend
        .dispatch(RunPlanNow {
            plan_id: plan.clone(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    assert_eq!(finished_run(&backend, &run).await, RunStateDto::Succeeded);
    let sealed: Vec<_> = files_under(&repo)
        .into_iter()
        .filter(|p| s(p).ends_with(".zip.age"))
        .collect();
    assert_eq!(sealed.len(), 1, "{:?}", files_under(&repo));
    assert!(
        files_under(&repo).iter().all(|p| !s(p).ends_with(".zip")),
        "no clear copy in the pen drive"
    );
    assert!(
        files_under(&repo)
            .iter()
            .any(|p| s(p).ends_with(".index.sqlite.age")),
        "the index next to it is encrypted too"
    );
    let bytes = std::fs::read(&sealed[0]).unwrap();
    assert!(bytes.starts_with(b"age-encryption.org/v1"));
    assert!(!contains(&bytes, "secreto"));
    let version = eventually("the version", 10, || async {
        versions(&backend).await.into_iter().next()
    })
    .await;

    // 2. The verification needs no password.
    let checked = backend
        .dispatch(VerifyVersion {
            version_id: version.id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(format!("{:?}", checked.status), "Available");

    // 3. Restore: locked → refused; unlocked → the clear files.
    let target = dir.path().join("restored");
    let locked = restore(&backend, &version.id, &target).await.unwrap_err();
    assert_eq!(locked.code(), "destination_locked");
    assert_eq!(locked.details(), usb);
    let wrong = backend
        .dispatch(UnlockDestination {
            destination_id: usb.clone(),
            password: Some(secret("otra-cosa-distinta")),
            recovery_key: None,
            remember: false,
        })
        .await
        .unwrap_err();
    assert_eq!(wrong.code(), "wrong_password");
    backend
        .dispatch(UnlockDestination {
            destination_id: usb.clone(),
            password: Some(secret(PASSWORD)),
            recovery_key: None,
            remember: false,
        })
        .await
        .unwrap();
    assert_eq!(
        restore(&backend, &version.id, &target).await.unwrap(),
        RestoreStateDto::Succeeded
    );
    assert_eq!(
        std::fs::read_to_string(target.join("index.html")).unwrap(),
        "<h1>secreto</h1>"
    );

    // The snapshots of the pen drive (written after the run, debounced).
    eventually("the snapshots", 30, || async {
        let config = repo.join(".arka/config/arka-config.xml.age");
        let catalog = repo.join(".arka/catalog.json");
        (config.is_file()
            && std::fs::read_to_string(&catalog).is_ok_and(|c| c.contains(&version.id)))
        .then_some(())
    })
    .await;
    assert!(!repo.join(".arka/config/arka-config.xml").exists());
    // Both sealed files carry their MAC (format §3.1): the key came from the identity when
    // the encryption was enabled, so the scheduled snapshot did not need the password.
    for mac in ["arka-config.xml.age.mac", "config-password.age.mac"] {
        let text = std::fs::read_to_string(repo.join(".arka/config").join(mac)).unwrap();
        assert_eq!(text.trim().len(), 64, "{mac}: {text}");
    }
    backend.shutdown().await;

    // 4. No secret in the database, the logs or the staging area.
    for file in files_under(&first) {
        let bytes = std::fs::read(&file).unwrap_or_default();
        for needle in [PASSWORD, DB_PASSWORD, words.as_str(), "AGE-SECRET-KEY-1"] {
            assert!(
                !contains(&bytes, needle),
                "{} holds a secret",
                file.display()
            );
        }
        assert!(
            !s(&file).contains("staging") || !s(&file).ends_with(".zip"),
            "left in the staging area: {}",
            file.display()
        );
    }
    let snapshot = std::fs::read(repo.join(".arka/config/arka-config.xml.age")).unwrap();
    assert!(!contains(&snapshot, "db-01"), "the snapshot is encrypted");

    // 5. A new Arka recovers everything from the pen drive.
    let second = dir.path().join("arka-2");
    let backend = start(&second, watcher.clone()).await;
    let sources = backend.ask(DetectRecoverySources).await.unwrap();
    let source = sources
        .iter()
        .find(|s| s.volume_uuid.as_deref() == Some(USB_UUID))
        .expect("the pen drive is found");
    assert!(source.encrypted && source.has_config);
    assert_eq!(source.root.as_deref(), Some("Arka"));
    let open = |password: Option<&str>| OpenRecoverySource {
        destination_id: None,
        volume_uuid: Some(USB_UUID.into()),
        root: Some("Arka".into()),
        kind: None,
        password: password.map(secret),
        recovery_key: None,
        remember: false,
    };
    let err = backend.dispatch(open(None)).await.unwrap_err();
    assert_eq!(err.code(), "destination_locked");
    // With the recovery key instead of the password it opens too.
    let destination = backend
        .dispatch(OpenRecoverySource {
            recovery_key: Some(secret(&words.to_uppercase())),
            ..open(None)
        })
        .await
        .unwrap();
    let snapshot = backend
        .ask(GetRecoverySnapshot {
            destination_id: destination.clone(),
        })
        .await
        .unwrap();
    assert!(snapshot.encrypted);
    assert!(
        !snapshot.unauthenticated,
        "the MAC checks with the identity"
    );
    assert_eq!(snapshot.versions, 1);
    // Someone who can write to the pen drive seals another configuration to its public key
    // (here: other bytes): the MAC no longer matches and the snapshot is refused.
    let config_dir = repo.join(".arka/config");
    let sealed = std::fs::read(config_dir.join("arka-config.xml.age")).unwrap();
    let mut forged = sealed.clone();
    let last = forged.len() - 1;
    forged[last] ^= 0x01;
    std::fs::write(config_dir.join("arka-config.xml.age"), &forged).unwrap();
    let tampered = backend
        .ask(GetRecoverySnapshot {
            destination_id: destination.clone(),
        })
        .await
        .unwrap_err();
    assert_eq!(tampered.code(), "metadata_tampered");
    // A snapshot of an older Arka (no MAC) is accepted, flagged.
    std::fs::write(config_dir.join("arka-config.xml.age"), &sealed).unwrap();
    let macs: Vec<(PathBuf, Vec<u8>)> = ["arka-config.xml.age.mac", "config-password.age.mac"]
        .iter()
        .map(|m| {
            let path = config_dir.join(m);
            let bytes = std::fs::read(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            (path, bytes)
        })
        .collect();
    let old = backend
        .ask(GetRecoverySnapshot {
            destination_id: destination.clone(),
        })
        .await
        .unwrap();
    assert!(old.unauthenticated && old.xml.is_some());
    for (path, bytes) in macs {
        std::fs::write(path, bytes).unwrap();
    }
    let imported = backend
        .dispatch(ImportConfig {
            xml: snapshot.xml.unwrap(),
            password: snapshot.secrets_password.map(SecretString::from),
            decisions: vec![],
            default_action: ImportActionDto::Copy,
        })
        .await
        .unwrap();
    assert_eq!(imported.servers.created, 2);
    assert_eq!(imported.tasks.created, 1);
    assert!(
        imported.missing_secrets.is_empty(),
        "the password of db-01 travelled: {:?}",
        imported.missing_secrets
    );
    let rebuilt = backend.dispatch(RebuildCatalog).await.unwrap();
    assert_eq!(rebuilt.added, 1);
    let recovered = eventually("the rebuilt registry", 10, || async {
        Some(versions(&backend).await).filter(|v| !v.is_empty())
    })
    .await;
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].id, version.id);
    let target = dir.path().join("restored-2");
    assert_eq!(
        restore(&backend, &recovered[0].id, &target).await.unwrap(),
        RestoreStateDto::Succeeded
    );
    assert_eq!(
        std::fs::read_to_string(target.join("index.html")).unwrap(),
        "<h1>secreto</h1>"
    );
    backend.shutdown().await;
}
