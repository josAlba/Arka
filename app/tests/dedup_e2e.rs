//! End-to-end test of the incremental deduplicated copies (ADR-013) through the composition
//! root, on *Este Mac* (a folder of this computer): the first copy reads every file; a
//! second one with no changes reads nothing and writes one new tree; a change in the middle
//! of a big file adds one or two chunks; restoring everything and a selection gives the same
//! hashes; another Arka that shares the folder finds the three versions with
//! `RebuildCatalog`; and a run interrupted after its commit is adopted at start-up.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use arka_app::events::RecordingEmitter;
use arka_app::{Backend, BackendConfig};
use arka_application::commands::inputs::{
    AccessInput, OptionsInput, RetentionInput, ScheduleInput, SourceInput, VersionFormatInput,
};
use arka_application::commands::restore_inputs::{RestoreItemInput, RestoreTargetInput};
use arka_application::commands::{CreatePlan, RegisterServer, RunPlanNow, StartRestore};
use arka_application::dto::{
    AccessKindDto, ConflictPolicyDto, RestoreStateDto, RunStateDto, VersionDto,
};
use arka_application::ops::commands::RebuildCatalog;
use arka_application::ports::PageRequest;
use arka_application::queries::{
    GetRestoreDetail, GetRunDetail, GetVersionReport, ListVersions, VersionFilterInput,
};
use arka_infrastructure::destinations::StaticVolumeWatcher;
use arka_infrastructure::secrets::MemorySecretStore;
use sha2::Digest;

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

/// Older than the "racy" window of the change detection.
fn age(path: &Path, minutes: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(SystemTime::now() - Duration::from_secs(minutes * 60))
        .unwrap();
}

fn sha(bytes: &[u8]) -> String {
    arka_dedup::hex::encode(&sha2::Sha256::digest(bytes))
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
                out.insert(rel, sha(&std::fs::read(&p).unwrap()));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

async fn start(dir: &Path, repository: Option<&Path>) -> Backend {
    let mut config = BackendConfig::in_dir(
        dir,
        Arc::new(MemorySecretStore::new()),
        Arc::new(RecordingEmitter::new()),
    );
    if let Some(repository) = repository {
        config.repository_root = repository.to_path_buf();
    }
    config.volumes = Some(Arc::new(StaticVolumeWatcher::new()));
    Backend::start(config).await.unwrap()
}

async fn plan(backend: &Backend, source: &Path) -> String {
    plan_keeping(backend, source, 10).await
}

async fn plan_keeping(backend: &Backend, source: &Path, keep_last: u32) -> String {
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
                keep_last: Some(keep_last),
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

async fn run(backend: &Backend, plan: &str) -> RunStateDto {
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
            if d.state != RunStateDto::Succeeded {
                eprintln!("run detail: {d:#?}");
            }
            return d.state;
        }
        assert!(Instant::now() < deadline, "the run did not finish: {d:#?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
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

/// Waits until the plan has `n` versions (the registry is a projection).
async fn versions_n(backend: &Backend, plan: &str, n: usize) -> Vec<VersionDto> {
    eventually("the versions", 30, || async {
        let v = versions(backend, plan).await;
        (v.len() == n).then_some(v)
    })
    .await
}

/// The `dedup` row of the tree of a version.
fn dedup_row(repository: &Path, version: &VersionDto) -> arka_dedup::tree::TreeDedup {
    let file = repository.join(&version.file);
    assert!(
        file.is_file(),
        "{} is not in the repository",
        file.display()
    );
    let scratch = tempfile::tempdir().unwrap();
    let reader = arka_dedup::tree::TreeReader::open(
        std::io::BufReader::new(std::fs::File::open(&file).unwrap()),
        &scratch.path().join("tree.sqlite"),
    )
    .unwrap();
    reader.dedup().unwrap().expect("a dedup row")
}

async fn restore(backend: &Backend, version: &str, target: &Path, subset: Vec<String>) {
    let restore = backend
        .dispatch(StartRestore {
            items: vec![RestoreItemInput {
                version_id: version.to_owned(),
                target: RestoreTargetInput::LocalFolder {
                    path: s(target),
                    conflict: ConflictPolicyDto::Overwrite,
                    subset,
                },
            }],
            point_in_time: None,
            safety_backup: false,
        })
        .await
        .unwrap()
        .to_string();
    let state = eventually("the restore to finish", 90, || async {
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
        .then(|| {
            if d.summary.state != RestoreStateDto::Succeeded {
                eprintln!("restore detail: {d:#?}");
            }
            d.summary.state
        })
    })
    .await;
    assert_eq!(state, RestoreStateDto::Succeeded);
}

fn packs(repository: &Path) -> Vec<PathBuf> {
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
    walk(&repository.join(".arka/dedup/packs"), &mut out);
    out
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incremental_copies_read_only_what_changed_and_restore_with_equal_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("site");
    std::fs::create_dir_all(source.join("img/logos")).unwrap();
    std::fs::create_dir_all(source.join("empty")).unwrap();
    let big = source.join("data.bin");
    std::fs::write(&big, noise(7, 6 * 1024 * 1024 + 123)).unwrap();
    std::fs::write(source.join("index.html"), b"<h1>Arka</h1>\n").unwrap();
    std::fs::write(source.join("img/logos/a.png"), noise(1, 40_000)).unwrap();
    // The same content twice: one chunk.
    std::fs::write(source.join("img/b.png"), noise(1, 40_000)).unwrap();
    std::fs::write(source.join("empty.txt"), b"").unwrap();
    for f in [
        "data.bin",
        "index.html",
        "img/logos/a.png",
        "img/b.png",
        "empty.txt",
    ] {
        age(&source.join(f), 60);
    }

    let data = dir.path().join("arka");
    let backend = start(&data, None).await;
    let repository = data.join("ArkaBackups");
    let plan = plan(&backend, &source).await;

    // 1. The first copy reads everything.
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let v = versions_n(&backend, &plan, 1).await;
    assert!(v[0].file.ends_with(".tree.zst"), "{}", v[0].file);
    let first = dedup_row(&repository, &v[0]);
    assert_eq!((first.files_read, first.files_reused), (5, 0));
    assert!(first.chunks_new >= 6, "{first:?}");
    assert!(!packs(&repository).is_empty());
    assert!(
        repository.join(".arka/dedup/repo.json").is_file(),
        "the repository is initialised"
    );

    // 2. Nothing changed: nothing read, one new tree, no new chunk.
    let packs_before = packs(&repository).len();
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let v = versions_n(&backend, &plan, 2).await;
    let second = dedup_row(&repository, &v[1]);
    assert_eq!((second.files_read, second.files_reused), (0, 5));
    assert_eq!(second.chunks_new, 0);
    assert_eq!(second.parent_version.as_deref(), Some(v[0].id.as_str()));
    assert_eq!(packs(&repository).len(), packs_before, "no new pack");

    // 3. One byte in the middle of the big file: one or two new chunks.
    {
        let mut f = std::fs::File::options().write(true).open(&big).unwrap();
        f.seek(SeekFrom::Start(3 * 1024 * 1024)).unwrap();
        f.write_all(b"!").unwrap();
    }
    age(&big, 30);
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let v = versions_n(&backend, &plan, 3).await;
    let third = dedup_row(&repository, &v[2]);
    assert_eq!((third.files_read, third.files_reused), (1, 4));
    assert!(
        (1..=2).contains(&third.chunks_new),
        "a change in the middle adds one or two chunks: {third:?}"
    );

    // The report reads the tree like any index.
    let report = backend
        .ask(GetVersionReport {
            version_id: v[2].id.clone(),
        })
        .await
        .unwrap();
    assert!(report.has_index, "the tree is the index of the version");
    assert_eq!(report.format_version, Some(3));

    // 4. Restore everything and a selection: the same hashes.
    let all = dir.path().join("restore-all");
    restore(&backend, &v[2].id, &all, vec![]).await;
    assert_eq!(tree_hashes(&all), tree_hashes(&source));
    let some = dir.path().join("restore-some");
    restore(&backend, &v[0].id, &some, vec!["img/**".into()]).await;
    let restored = tree_hashes(&some);
    assert_eq!(
        restored.keys().cloned().collect::<Vec<_>>(),
        vec!["img/b.png".to_owned(), "img/logos/a.png".to_owned()]
    );
    let original = tree_hashes(&source);
    for (path, hash) in &restored {
        assert_eq!(Some(hash), original.get(path), "{path}");
    }
    backend.shutdown().await;

    // 5. Another Arka on the same folder finds the three versions (RebuildCatalog).
    let other = dir.path().join("other");
    let backend = start(&other, Some(&repository)).await;
    let plan = self::plan(&backend, &source).await;
    let rebuilt = backend.dispatch(RebuildCatalog).await.unwrap();
    assert_eq!(rebuilt.added, 3, "{rebuilt:?}");
    let v = versions_n(&backend, &plan, 3).await;
    assert!(v.iter().all(|v| v.file.ends_with(".tree.zst")));
    // This Arka has another deduplication key (another epoch): its next copy reads every
    // file once, and the versions of the other one still restore.
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let v = versions_n(&backend, &plan, 4).await;
    let fourth = dedup_row(&repository, &v[3]);
    assert_eq!(fourth.files_read, 5, "a new key is a new epoch");
    let again = other.join("restore");
    restore(&backend, &v[1].id, &again, vec![]).await;
    let mut before = tree_hashes(&source);
    before.insert("data.bin".into(), sha(&noise(7, 6 * 1024 * 1024 + 123)));
    assert_eq!(
        tree_hashes(&again),
        before,
        "version 2 has the original big file"
    );
    backend.shutdown().await;
}

/// Bytes of every pack of the repository.
fn pack_bytes(repository: &Path) -> u64 {
    // A compaction can delete a pack between the listing and the `metadata`: it is gone,
    // not an error (this runs while the compaction is in flight).
    packs(repository)
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_retention_deletes_trees_and_the_compaction_frees_their_chunks() {
    use arka_application::storage::commands::CompactRepository;
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("site");
    std::fs::create_dir_all(&source).unwrap();
    let a = source.join("a.bin");
    std::fs::write(&a, noise(41, 3 * 1024 * 1024)).unwrap();
    std::fs::write(source.join("b.bin"), noise(42, 2 * 1024 * 1024)).unwrap();
    for f in ["a.bin", "b.bin"] {
        age(&source.join(f), 10);
    }
    let repository = dir.path().join("ArkaBackups");
    let backend = start(dir.path(), Some(&repository)).await;
    let plan = plan_keeping(&backend, &source, 1).await;
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let first = versions_n(&backend, &plan, 1).await;
    let first_tree = repository.join(&first[0].file);
    assert!(first_tree.is_file());

    // `a.bin` changes completely: the second copy keeps only itself (keep_last = 1), so
    // the tree of the first one goes and its chunks of `a.bin` become garbage.
    std::fs::write(&a, noise(43, 3 * 1024 * 1024)).unwrap();
    age(&a, 5);
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let both = versions_n(&backend, &plan, 2).await;
    eventually("the first tree deleted by the retention", 30, || async {
        (!first_tree.exists()).then_some(())
    })
    .await;
    assert!(
        !repository
            .join(format!("{}.sha256", first[0].file))
            .exists()
    );
    let before = pack_bytes(&repository);

    backend
        .dispatch(CompactRepository {
            destination_id: arka_domain::storage::THIS_MAC_DESTINATION.to_string(),
        })
        .await
        .unwrap();
    let after = eventually("the compaction to free the old chunks", 60, || async {
        let now = pack_bytes(&repository);
        (now + 2 * 1024 * 1024 < before).then_some(now)
    })
    .await;
    assert!(after > 0);

    // The version that stays restores with the same hashes.
    let second = both.iter().find(|v| v.id != first[0].id).unwrap();
    let target = dir.path().join("restored");
    restore(&backend, &second.id, &target, vec![]).await;
    assert_eq!(tree_hashes(&target), tree_hashes(&source));
}

/// ADR-013 §4, SDD §16.4: *Este Mac* encrypts. The incremental copies run locked (no
/// password), nothing of the repository is in clear, the verification needs no password,
/// restoring answers `destination_locked` until it is unlocked and then gives the same
/// hashes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn incremental_copies_to_an_encrypted_destination_restore_after_unlocking() {
    use arka_application::ops::commands::VerifyVersion;
    use arka_application::storage::commands::{
        EnableDestinationEncryption, LockDestination, UnlockDestination,
    };
    use arka_application::storage::queries::PrepareDestinationEncryption;
    use secrecy::SecretString;

    const PASSWORD: &str = "Tr3s-Tigres-Tristes-2026";
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("site");
    std::fs::create_dir_all(source.join("privado")).unwrap();
    std::fs::write(source.join("data.bin"), noise(51, 3 * 1024 * 1024 + 7)).unwrap();
    std::fs::write(
        source.join("privado/nominas-secretas.csv"),
        "CONTENIDO-SECRETO;".repeat(2000),
    )
    .unwrap();
    for f in ["data.bin", "privado/nominas-secretas.csv"] {
        age(&source.join(f), 30);
    }
    let repository = dir.path().join("ArkaBackups");
    let backend = start(dir.path(), Some(&repository)).await;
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
            destination_id: this_mac.clone(),
        })
        .await
        .unwrap();
    let plan = plan(&backend, &source).await;

    // Two copies, locked: the second reads nothing.
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    assert_eq!(run(&backend, &plan).await, RunStateDto::Succeeded);
    let v = versions_n(&backend, &plan, 2).await;
    assert!(v[1].file.ends_with(".tree.zst"), "{}", v[1].file);
    let stored = repository.join(format!("{}.age", v[1].file));
    assert!(stored.is_file(), "the tree is stored encrypted");
    assert!(!repository.join(&v[1].file).exists(), "never in clear");
    let mut all = Vec::new();
    let mut stack = vec![repository.clone()];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).unwrap().flatten() {
            if e.path().is_dir() {
                stack.push(e.path());
            } else {
                all.push(e.path());
            }
        }
    }
    for path in &all {
        let bytes = std::fs::read(path).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(!text.contains("CONTENIDO-SECRETO"), "{}", path.display());
        assert!(!text.contains("nominas-secretas"), "{}", path.display());
    }
    assert!(all.iter().any(|p| p.ends_with(".arka/dedup/key.age")));

    // The verification compares the hash of the file as stored: no password.
    let checked = backend
        .dispatch(VerifyVersion {
            version_id: v[1].id.clone(),
        })
        .await
        .unwrap();
    assert_eq!(format!("{:?}", checked.status), "Available");

    // Restore: locked → destination_locked; unlocked → the same files.
    let target = dir.path().join("restored");
    let locked = backend
        .dispatch(StartRestore {
            items: vec![RestoreItemInput {
                version_id: v[1].id.clone(),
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
        .unwrap_err();
    assert_eq!(locked.code(), "destination_locked");
    backend
        .dispatch(UnlockDestination {
            destination_id: this_mac,
            password: Some(SecretString::from(PASSWORD)),
            recovery_key: None,
            remember: false,
        })
        .await
        .unwrap();
    restore(&backend, &v[0].id, &target, vec![]).await;
    assert_eq!(tree_hashes(&target), tree_hashes(&source));
}
