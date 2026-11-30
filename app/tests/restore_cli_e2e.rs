//! Recovering without Arka (SDD §16.4, issue #38): the repositories the app writes, in clear
//! and encrypted, restored with `arka-restore` give the same SHA-256 as the source; a wrong
//! password has its exit code; the repository carries `RECOVERY.md` and, in a volume, the
//! `arka-restore` of this system.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use arka_app::events::RecordingEmitter;
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{
    AccessInput, OptionsInput, RetentionInput, ScheduleInput, SourceInput, VersionFormatInput,
};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow};
use arka_application::dto::{AccessKindDto, RunStateDto, VersionDto};
use arka_application::ports::PageRequest;
use arka_application::queries::{GetRunDetail, ListVersions, VersionFilterInput};
use arka_infrastructure::destinations::StaticVolumeWatcher;
use arka_infrastructure::secrets::MemorySecretStore;
use arka_restore::error::{EXIT_OK, EXIT_PASSWORD};
use sha2::Digest;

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

/// Older than the "racy" window of the change detection.
fn age(path: &Path) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(1800))
        .unwrap();
}

fn tree_hashes(root: &Path) -> BTreeMap<String, String> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(base, &p, out);
            } else {
                let rel = p
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let bytes = std::fs::read(&p).unwrap();
                out.insert(rel, arka_dedup::hex::encode(&sha2::Sha256::digest(&bytes)));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

/// A source with a big file (several chunks), a small one, an empty one and folders.
fn source(dir: &Path) -> PathBuf {
    let source = dir.join("site");
    std::fs::create_dir_all(source.join("img/logos")).unwrap();
    std::fs::create_dir_all(source.join("privado")).unwrap();
    std::fs::write(source.join("data.bin"), noise(7, 3 * 1024 * 1024 + 11)).unwrap();
    std::fs::write(source.join("img/logos/arka.svg"), "<svg/>".repeat(300)).unwrap();
    std::fs::write(source.join("privado/nominas.csv"), "uno;dos\n".repeat(900)).unwrap();
    std::fs::write(source.join("vacio.txt"), b"").unwrap();
    for f in [
        "data.bin",
        "img/logos/arka.svg",
        "privado/nominas.csv",
        "vacio.txt",
    ] {
        age(&source.join(f));
    }
    source
}

async fn start(dir: &Path, repository: &Path, tool: Option<PathBuf>) -> Backend {
    let mut config = BackendConfig::in_dir(
        dir,
        Arc::new(MemorySecretStore::new()),
        Arc::new(RecordingEmitter::new()),
    );
    config.repository_root = repository.to_path_buf();
    config.volumes = Some(Arc::new(StaticVolumeWatcher::new()));
    config.restore_tool = tool;
    Backend::start(config).await.unwrap()
}

async fn plan(backend: &Backend, source: &Path) -> String {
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
                root: s(source),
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

async fn copy(backend: &Backend, plan: &str) {
    let run = backend
        .dispatch(RunPlanNow {
            plan_id: plan.to_owned(),
            trigger: None,
        })
        .await
        .unwrap()
        .to_string();
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        let d = backend
            .ask(GetRunDetail {
                run_id: run.clone(),
            })
            .await
            .unwrap();
        if matches!(
            d.state,
            RunStateDto::Succeeded | RunStateDto::Failed | RunStateDto::Cancelled
        ) {
            assert_eq!(d.state, RunStateDto::Succeeded, "{d:#?}");
            return;
        }
        assert!(Instant::now() < deadline, "the run did not finish: {d:#?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn versions(backend: &Backend, plan: &str, n: usize) -> Vec<VersionDto> {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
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
        if items.len() == n {
            items.sort_by(|a, b| (&a.created_at, &a.file).cmp(&(&b.created_at, &b.file)));
            return items;
        }
        assert!(Instant::now() < deadline, "the versions did not appear");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Runs `arka-restore` in this process (its library), returning the exit code and output.
fn arka_restore(args: &[&str]) -> (i32, String) {
    let mut out = Vec::new();
    let code = arka_restore::run(args.iter().map(OsString::from), &mut out);
    (code, String::from_utf8_lossy(&out).into_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_repository_in_clear_is_restored_by_arka_restore_with_equal_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let source = source(dir.path());
    let repository = dir.path().join("ArkaBackups");
    // A stand-in for the bundled binary: the app copies whatever file it is given.
    let tool = dir.path().join("arka-restore-bin");
    std::fs::write(&tool, b"#!/bin/sh\necho arka-restore\n").unwrap();
    let backend = start(dir.path(), &repository, Some(tool.clone())).await;
    let plan = plan(&backend, &source).await;
    copy(&backend, &plan).await;
    std::fs::write(source.join("nuevo.txt"), b"segunda copia").unwrap();
    age(&source.join("nuevo.txt"));
    copy(&backend, &plan).await;
    let v = versions(&backend, &plan, 2).await;
    backend.shutdown().await;

    // RECOVERY.md and the tool of this system, next to it.
    let recovery = std::fs::read_to_string(repository.join(".arka/dedup/RECOVERY.md")).unwrap();
    assert!(recovery.contains("arka-restore restore"), "{recovery}");
    let copied = repository
        .join(".arka/dedup/tools")
        .join(arka_infrastructure::dedup::restore_tool_name());
    assert_eq!(
        std::fs::read(&copied).unwrap(),
        std::fs::read(&tool).unwrap()
    );

    let (code, listed) = arka_restore(&["list", &s(&repository)]);
    assert_eq!(code, EXIT_OK);
    assert!(listed.contains("incremental"), "{listed}");

    // The newest version restores to the source; the oldest lacks the new file.
    let out = dir.path().join("restored");
    let (code, said) = arka_restore(&["restore", &s(&repository), &v[1].file, &s(&out)]);
    assert_eq!(code, EXIT_OK, "{said}");
    assert_eq!(tree_hashes(&out), tree_hashes(&source));
    let old = dir.path().join("old");
    let (code, _) = arka_restore(&["restore", &s(&repository), &v[0].file, &s(&old)]);
    assert_eq!(code, EXIT_OK);
    let mut expected = tree_hashes(&source);
    expected.remove("nuevo.txt");
    assert_eq!(tree_hashes(&old), expected);

    // A selection.
    let some = dir.path().join("some");
    let (code, _) = arka_restore(&[
        "restore",
        &s(&repository),
        &v[1].file,
        &s(&some),
        "--include",
        "img",
    ]);
    assert_eq!(code, EXIT_OK);
    assert_eq!(
        tree_hashes(&some).keys().collect::<Vec<_>>(),
        vec!["img/logos/arka.svg"]
    );

    let (code, said) = arka_restore(&["check", &s(&repository), "--read-data"]);
    assert_eq!(code, EXIT_OK, "{said}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_encrypted_repository_is_restored_by_arka_restore_with_the_password_or_the_words() {
    use arka_application::storage::commands::{EnableDestinationEncryption, LockDestination};
    use arka_application::storage::queries::PrepareDestinationEncryption;
    use secrecy::SecretString;

    const PASSWORD: &str = "Tr3s-Tigres-Tristes-2026";
    let dir = tempfile::tempdir().unwrap();
    let source = source(dir.path());
    let repository = dir.path().join("ArkaBackups");
    let backend = start(dir.path(), &repository, None).await;
    let this_mac = arka_domain::storage::THIS_MAC_DESTINATION.to_string();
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
            destination_id: this_mac,
        })
        .await
        .unwrap();
    let plan = plan(&backend, &source).await;
    copy(&backend, &plan).await;
    let v = versions(&backend, &plan, 1).await;
    backend.shutdown().await;
    assert!(repository.join(format!("{}.age", v[0].file)).is_file());

    let password = dir.path().join("password.txt");
    std::fs::write(&password, PASSWORD).unwrap();
    let wrong = dir.path().join("wrong.txt");
    std::fs::write(&wrong, "no-es-esta").unwrap();
    let words = dir.path().join("words.txt");
    std::fs::write(&words, sheet.words.join(" ")).unwrap();

    let (code, listed) = arka_restore(&["list", &s(&repository)]);
    assert_eq!(code, EXIT_OK);
    assert!(listed.contains("cifrada"), "{listed}");

    let out = dir.path().join("restored");
    let (code, _) = arka_restore(&[
        "restore",
        &s(&repository),
        &v[0].file,
        &s(&out),
        "--password-file",
        &s(&wrong),
    ]);
    assert_eq!(code, EXIT_PASSWORD);

    let (code, said) = arka_restore(&[
        "restore",
        &s(&repository),
        &v[0].file,
        &s(&out),
        "--password-file",
        &s(&password),
    ]);
    assert_eq!(code, EXIT_OK, "{said}");
    assert_eq!(tree_hashes(&out), tree_hashes(&source));

    let by_words = dir.path().join("by-words");
    let (code, said) = arka_restore(&[
        "restore",
        &s(&repository),
        &v[0].file,
        &s(&by_words),
        "--recovery-key-file",
        &s(&words),
    ]);
    assert_eq!(code, EXIT_OK, "{said}");
    assert_eq!(tree_hashes(&by_words), tree_hashes(&source));

    let (code, said) = arka_restore(&[
        "check",
        &s(&repository),
        "--read-data",
        "--password-file",
        &s(&password),
    ]);
    assert_eq!(code, EXIT_OK, "{said}");
}
