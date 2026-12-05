//! The server file explorer (SDD §14.12) through the headless backend, on the multi-thread
//! runtime, with a server whose access is this computer: a backup of a big folder runs while
//! the explorer browses it, edits a file (and meets a conflict), uploads, downloads and
//! deletes through the transfer queue — its own semaphore, so nothing waits for the backup
//! of the same server. Then "Versiones en las copias" of a file of that backup, the activity
//! log (category `files`, never the content) and `files://transfers`.
//!
//! No Docker: `cargo test -p arka-app --test files_e2e`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_app::events::{FILES_TRANSFERS, RecordingEmitter};
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{AccessInput, RetentionInput, ScheduleInput, SourceInput};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow};
use arka_application::dto::{AccessKindDto, ActivityCategory, RunStateDto};
use arka_application::files::commands::{
    CreateRemoteFolder, DeleteRemotePaths, EnqueueDownload, EnqueueUpload, RenameRemotePath,
    SaveTextFile,
};
use arka_application::files::dto::{
    FsAccessDto, FsConflictChoiceDto, FsEntryKindDto, FsLineEndingDto, FsSaveOutcomeDto,
    FsTextFileDto, FsTransferStateDto, FsUploadChoiceDto,
};
use arka_application::files::queries::{
    GetFileExplorer, GetFileVersions, ListRemoteDir, ListTransfers, OpenTextFile, PreviewDelete,
    PreviewUpload, ReadVersionFile,
};
use arka_application::ports::ActivityPageRequest;
use arka_application::queries::{ActivityFilterInput, GetRunDetail, ListActivity};
use arka_domain::tasks::RemotePath;
use arka_infrastructure::secrets::MemorySecretStore;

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
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
}

fn s(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/")
}

async fn transfers_done(backend: &Backend, ids: &[String]) -> Vec<FsTransferStateDto> {
    eventually("the transfers to finish", 120, || async {
        let list = backend.ask(ListTransfers).await.unwrap();
        let states: Vec<_> = ids
            .iter()
            .map(|id| list.iter().find(|t| &t.id == id).unwrap().state)
            .collect();
        states.iter().all(|s| s.is_finished()).then_some(states)
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[allow(clippy::too_many_lines)]
async fn explore_edit_and_transfer_while_a_backup_of_the_same_server_runs() {
    let dir = tempfile::tempdir().unwrap();
    let site = dir.path().join("site");
    std::fs::create_dir_all(site.join("config")).unwrap();
    // Big enough for its backup to still run while the explorer works.
    for i in 0..40u32 {
        let bytes: Vec<u8> = (0..3_000_000u32)
            .map(|x| (x.wrapping_mul(2_654_435_761).wrapping_add(i) >> 13) as u8)
            .collect();
        std::fs::write(site.join(format!("blob-{i}.bin")), bytes).unwrap();
    }
    std::fs::write(
        site.join("config/app.env"),
        "DB_PASSWORD=s3cr3t-value\nMODE=prod\r\n",
    )
    .unwrap();
    let desktop = dir.path().join("desktop");
    std::fs::create_dir_all(desktop.join("fotos")).unwrap();
    std::fs::write(desktop.join("fotos/a.jpg"), vec![1u8; 200_000]).unwrap();
    std::fs::write(desktop.join("fotos/b.jpg"), vec![2u8; 100_000]).unwrap();
    std::fs::write(desktop.join("nota.txt"), "hola").unwrap();
    let downloads = dir.path().join("downloads");

    let emitter = Arc::new(RecordingEmitter::new());
    let backend = Backend::start(BackendConfig::in_dir(
        dir.path(),
        Arc::new(MemorySecretStore::new()),
        emitter.clone(),
    ))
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

    // The explorer: the task root is where it opens.
    let explorer = backend
        .ask(GetFileExplorer {
            server_id: server.clone(),
            access: None,
        })
        .await
        .unwrap();
    assert_eq!(explorer.default_access, FsAccessDto::Local);
    assert_eq!(
        explorer.start_path,
        RemotePath::new(s(&site)).unwrap().as_str()
    );

    // The explorer browses and edits…
    let listing = backend
        .ask(ListRemoteDir {
            server_id: server.clone(),
            access: None,
            path: s(&site),
        })
        .await
        .unwrap();
    assert_eq!(listing.entries[0].name, "config");
    assert_eq!(listing.entries[0].kind, FsEntryKindDto::Directory);

    let env = format!("{}/config/app.env", s(&site));
    let FsTextFileDto::Text {
        content,
        line_ending,
        stamp,
        secret_like,
        ..
    } = backend
        .ask(OpenTextFile {
            server_id: server.clone(),
            access: None,
            path: env.clone(),
        })
        .await
        .unwrap()
    else {
        panic!("text expected");
    };
    assert!(secret_like);
    assert_eq!(content, "DB_PASSWORD=s3cr3t-value\nMODE=prod\n");
    let save = |content: &str, expected, force| SaveTextFile {
        server_id: server.clone(),
        access: None,
        path: env.clone(),
        content: content.into(),
        encoding: arka_application::files::dto::FsEncodingDto::Utf8,
        line_ending: FsLineEndingDto::Crlf,
        bom: false,
        expected,
        force,
    };
    assert_eq!(line_ending, FsLineEndingDto::Crlf);
    // Someone else changes it on disk: the save is a conflict and writes nothing.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    std::fs::write(site.join("config/app.env"), "DB_PASSWORD=other\r\n").unwrap();
    let outcome = backend
        .dispatch(save(
            "DB_PASSWORD=mine\nMODE=prod\n",
            Some(stamp.clone()),
            false,
        ))
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        FsSaveOutcomeDto::Conflict { current: Some(_) }
    ));
    assert_eq!(
        std::fs::read_to_string(site.join("config/app.env")).unwrap(),
        "DB_PASSWORD=other\r\n"
    );
    let outcome = backend
        .dispatch(save("DB_PASSWORD=mine\nMODE=prod\n", None, true))
        .await
        .unwrap();
    assert!(matches!(outcome, FsSaveOutcomeDto::Saved { .. }));
    assert_eq!(
        std::fs::read_to_string(site.join("config/app.env")).unwrap(),
        "DB_PASSWORD=mine\r\nMODE=prod\r\n"
    );

    // A backup of the same server starts, and the explorer goes on beside it…
    let run = backend
        .dispatch(RunPlanNow {
            plan_id: plan.clone(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    eventually("the backup to run", 30, || async {
        let d = backend
            .ask(GetRunDetail {
                run_id: run.clone(),
            })
            .await
            .unwrap();
        (d.state == RunStateDto::Running).then_some(())
    })
    .await;

    let started = Instant::now();
    let uploads = s(&site.join("uploads"));
    backend
        .dispatch(CreateRemoteFolder {
            server_id: server.clone(),
            access: Some(FsAccessDto::Local),
            path: s(&site),
            name: "uploads".into(),
        })
        .await
        .unwrap();
    let preview = backend
        .ask(PreviewUpload {
            server_id: server.clone(),
            access: None,
            remote_dir: uploads.clone(),
            local_paths: vec![s(&desktop.join("fotos")), s(&desktop.join("nota.txt"))],
        })
        .await
        .unwrap();
    assert_eq!(
        (preview.items[0].files, preview.items[0].size),
        (2, 300_000)
    );
    let ids = backend
        .dispatch(EnqueueUpload {
            server_id: server.clone(),
            access: None,
            remote_dir: uploads.clone(),
            items: preview
                .items
                .iter()
                .map(|i| FsUploadChoiceDto {
                    local_path: i.local_path.clone(),
                    conflict: FsConflictChoiceDto::KeepBoth,
                })
                .collect(),
        })
        .await
        .unwrap();
    assert!(
        transfers_done(&backend, &ids)
            .await
            .iter()
            .all(|s| *s == FsTransferStateDto::Succeeded)
    );
    assert!(site.join("uploads/fotos/b.jpg").exists());
    // The uploads did not wait for the backup of the same server (its own semaphore).
    let during = backend
        .ask(GetRunDetail {
            run_id: run.clone(),
        })
        .await
        .unwrap()
        .state;
    assert_eq!(
        during,
        RunStateDto::Running,
        "the backup should still be running"
    );
    let ids = backend
        .dispatch(EnqueueDownload {
            server_id: server.clone(),
            access: None,
            paths: vec![format!("{uploads}/fotos")],
            local_dir: s(&downloads),
        })
        .await
        .unwrap();
    assert_eq!(
        transfers_done(&backend, &ids).await,
        vec![FsTransferStateDto::Succeeded]
    );
    assert_eq!(
        std::fs::read(downloads.join("fotos/a.jpg")).unwrap().len(),
        200_000
    );
    backend
        .dispatch(RenameRemotePath {
            server_id: server.clone(),
            access: None,
            path: format!("{uploads}/nota.txt"),
            new_name: "leeme.txt".into(),
        })
        .await
        .unwrap();
    let impact = backend
        .ask(PreviewDelete {
            server_id: server.clone(),
            access: None,
            paths: vec![uploads.clone()],
        })
        .await
        .unwrap();
    assert_eq!((impact.files, impact.dirs, impact.bytes), (3, 2, 300_004));
    assert_eq!(impact.covered.len(), 1);
    let id = backend
        .dispatch(DeleteRemotePaths {
            server_id: server.clone(),
            access: None,
            paths: vec![uploads.clone()],
        })
        .await
        .unwrap();
    assert_eq!(
        transfers_done(&backend, &[id]).await,
        vec![FsTransferStateDto::Succeeded]
    );
    assert!(!site.join("uploads").exists());

    // The backup was never in the way: it is still the same run, and it ends well.
    let state = eventually("the backup to finish", 300, || async {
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
        .then_some((d.state, d.error))
    })
    .await;
    assert!(started.elapsed() < Duration::from_secs(120));
    assert_eq!(state.0, RunStateDto::Succeeded, "{:?}", state.1);

    // "Versiones en las copias" of a file of that backup, and its content in the version.
    let blob = format!("{}/blob-3.bin", s(&site));
    let versions = eventually("the file in the index", 30, || async {
        let v = backend
            .ask(GetFileVersions {
                server_id: server.clone(),
                path: blob.clone(),
            })
            .await
            .unwrap();
        (!v.versions.is_empty()).then_some(v)
    })
    .await;
    assert_eq!(versions.versions[0].size, 3_000_000);
    assert!(versions.versions[0].changed);
    let in_version = backend
        .ask(ReadVersionFile {
            version_id: versions.versions[0].version_id.clone(),
            path: blob,
        })
        .await
        .unwrap();
    assert!(
        matches!(
            in_version,
            FsTextFileDto::Binary {
                size: 3_000_000,
                ..
            }
        ),
        "{in_version:?}"
    );

    // The audit: uploads, the edit, the rename and the deletion; never the content.
    let activity = eventually("the activity entries", 20, || async {
        let page = backend
            .ask(ListActivity {
                filter: ActivityFilterInput {
                    categories: vec![ActivityCategory::Files],
                    ..ActivityFilterInput::default()
                },
                page: ActivityPageRequest::first(50),
            })
            .await
            .unwrap();
        (page.items.len() >= 6).then_some(page.items)
    })
    .await;
    let text: Vec<_> = activity.iter().map(|a| a.message.as_str()).collect();
    assert!(
        text.iter()
            .all(|m| !m.contains("s3cr3t") && !m.contains("mine")),
        "{text:?}"
    );
    assert!(text.iter().any(|m| m.starts_with("Editado")), "{text:?}");
    assert!(text.iter().any(|m| m.starts_with("Eliminado")), "{text:?}");
    // The queue is sampled at most every 200 ms.
    eventually("files://transfers", 5, || async {
        (emitter.count(FILES_TRANSFERS) > 0).then_some(())
    })
    .await;

    backend.shutdown().await;
}
