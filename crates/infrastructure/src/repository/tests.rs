use std::path::Path;
use std::sync::{Arc, Mutex};

use arka_application::ports::{Delivery, DestinationStore, StagingArea, Transfer, TransferContext};
use arka_domain::shared::{RunId, Sha256};
use arka_domain::tasks::RepoSubdir;
use futures::io::{AsyncReadExt, AsyncWriteExt};
use tokio_util::sync::CancellationToken;

use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    staging_root: PathBuf,
    storage: Arc<LocalStorage>,
    staging: LocalStaging,
    destination: VolumeDestination,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("ArkaBackups");
    let staging_root = dir.path().join("Caches/Arka/staging");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&root)
            .with_staging(&staging_root)
            .with_volumes_dir(dir.path().join("Volumes")),
    ));
    Fixture {
        _dir: dir,
        root,
        staging_root,
        staging: LocalStaging::new(storage.clone()),
        destination: VolumeDestination::new(storage.clone()),
        storage,
    }
}

fn target(name: &str) -> RepositoryPath {
    RepositoryPath::new(format!("web-01/db-shop/{name}")).unwrap()
}

/// The folder is private to the user (`0700`). Only Unix has modes: on Windows the
/// folders inherit the ACL of their parent (documented no-op).
fn assert_private(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700, "{}", path.display());
    }
    #[cfg(not(unix))]
    assert!(path.is_dir(), "{}", path.display());
}

/// `root` + a `/`-separated path with the native separator.
fn under(root: &Path, relative: &str) -> PathBuf {
    native_join(root, relative)
}

fn sha(c: char) -> Sha256 {
    Sha256::new(c.to_string().repeat(64)).unwrap()
}

/// A context that records the bytes reported.
fn recording() -> (TransferContext, Arc<Mutex<u64>>) {
    let seen = Arc::new(Mutex::new(0));
    let sink = seen.clone();
    let ctx = TransferContext::new(CancellationToken::new(), move |t: Transfer| {
        *sink.lock().unwrap() = t.bytes;
    });
    (ctx, seen)
}

/// A staged file of `run` with `bytes`, as the archiver leaves it.
async fn staged(f: &Fixture, run: RunId, name: &str, bytes: &[u8]) -> PathBuf {
    let path = f.staging.path(run, name).await.unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

#[tokio::test]
async fn delivery_moves_the_staged_file_with_its_sidecar() {
    let f = fixture();
    let run = RunId::new();
    let file = staged(&f, run, "2026-11-26_031500.zip", b"zip bytes").await;
    let t = target("2026-11-26_031500.zip");
    assert!(!f.destination.exists(&t).await.unwrap());

    let (ctx, seen) = recording();
    let stored = f
        .destination
        .store(&file, &t, &sha('a'), Delivery::Move, &ctx)
        .await
        .unwrap();
    assert_eq!(stored.path, t);
    assert_eq!(stored.size.bytes(), 9);
    assert_eq!(*seen.lock().unwrap(), 9, "bytes reported");
    assert!(!file.exists(), "moved, not copied");
    assert!(f.destination.exists(&t).await.unwrap());
    assert_eq!(f.storage.absolute(&t), under(&f.root, t.as_str()));
    assert_eq!(
        std::fs::read_to_string(under(
            &f.root,
            "web-01/db-shop/2026-11-26_031500.zip.sha256"
        ))
        .unwrap(),
        format!("{}  2026-11-26_031500.zip\n", "a".repeat(64))
    );

    assert_private(&f.root);
    assert_private(&f.root.join("web-01"));
    assert_private(&under(&f.root, "web-01/db-shop"));
    let marker: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(f.root.join(MARKER_FILE)).unwrap()).unwrap();
    assert_eq!(marker["format"], "arka-repository");
    assert_eq!(marker["format_version"], 1);
    assert!(marker["repository_id"].as_str().is_some());

    // Never overwrite a version.
    let other = staged(&f, run, "again.zip", b"other").await;
    let again = f
        .destination
        .store(&other, &t, &sha('b'), Delivery::Move, &ctx)
        .await
        .unwrap_err();
    assert!(matches!(again, StoreError::Io(_)), "{again:?}");
    assert_eq!(
        std::fs::read(under(&f.root, t.as_str())).unwrap(),
        b"zip bytes"
    );
}

#[tokio::test]
async fn copy_delivery_keeps_the_staged_file() {
    let f = fixture();
    let file = staged(&f, RunId::new(), "v.zip", b"zip").await;
    let (ctx, _) = recording();
    f.destination
        .store(&file, &target("v.zip"), &sha('c'), Delivery::Copy, &ctx)
        .await
        .unwrap();
    assert!(file.exists(), "other destinations still need it");
    assert_eq!(
        std::fs::read(under(&f.root, "web-01/db-shop/v.zip")).unwrap(),
        b"zip"
    );
}

#[tokio::test]
async fn a_failed_delivery_leaves_nothing() {
    let f = fixture();
    let missing = f.staging_root.join("nope.zip");
    let (ctx, _) = recording();
    let t = target("v.zip");
    assert!(
        f.destination
            .store(&missing, &t, &sha('d'), Delivery::Move, &ctx)
            .await
            .is_err()
    );
    assert!(!f.destination.exists(&t).await.unwrap());
    let dir = under(&f.root, "web-01/db-shop");
    assert_eq!(
        std::fs::read_dir(dir).unwrap().count(),
        0,
        "no sidecar left"
    );

    // A cancelled delivery does nothing.
    let file = staged(&f, RunId::new(), "v.zip", b"zip").await;
    let token = CancellationToken::new();
    token.cancel();
    let cancelled = TransferContext::new(token, |_: Transfer| {});
    assert!(
        f.destination
            .store(&file, &t, &sha('d'), Delivery::Move, &cancelled)
            .await
            .is_err()
    );
    assert!(file.exists());
    assert!(!f.destination.exists(&t).await.unwrap());
}

#[tokio::test]
async fn delete_removes_the_version_and_its_sidecar() {
    let f = fixture();
    let t = target("v.zip");
    let file = staged(&f, RunId::new(), "v.zip", b"zip").await;
    let (ctx, _) = recording();
    f.destination
        .store(&file, &t, &sha('a'), Delivery::Move, &ctx)
        .await
        .unwrap();
    let sidecar = under(&f.root, "web-01/db-shop/v.zip.sha256");
    assert!(sidecar.exists());

    f.destination.delete(&t).await.unwrap();
    assert!(!sidecar.exists());
    assert!(!f.destination.exists(&t).await.unwrap());
    assert!(matches!(
        f.destination.delete(&t).await.unwrap_err(),
        StoreError::NotFound(_)
    ));
}

#[tokio::test]
async fn orphans_are_removed_and_versions_kept() {
    let f = fixture();
    let keep = target("keep.zip");
    let file = staged(&f, RunId::new(), "keep.zip", b"zip").await;
    let (ctx, _) = recording();
    f.destination
        .store(&file, &keep, &sha('c'), Delivery::Move, &ctx)
        .await
        .unwrap();
    let dir = under(&f.root, "web-01/db-shop");
    for leftover in [
        "crash.zip.partial",
        "crash2.zip.arka-copy",
        "lost.zip.sha256",
        "x.zip.sha256.tmp",
    ] {
        std::fs::write(dir.join(leftover), b"x").unwrap();
    }
    let subdir = RepoSubdir::parse("web-01/db-shop").unwrap();
    assert_eq!(f.destination.remove_orphans(&subdir).await.unwrap(), 4);
    let mut left: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    left.sort();
    assert_eq!(left, vec!["keep.zip", "keep.zip.sha256"]);
    let other = RepoSubdir::parse("web-02/db-crm").unwrap();
    assert_eq!(f.destination.remove_orphans(&other).await.unwrap(), 0);
}

/// The cleanup of leftovers (the synchronizer, the end of another run) running while a
/// delivery goes on never takes its files: not the index delivered before the version, not
/// the temporary copy, not the sidecar written first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_cleanup_never_takes_the_files_of_a_delivery_going_on() {
    let f = fixture();
    let subdir = RepoSubdir::parse("web-01/db-shop").unwrap();
    let dir = under(&f.root, "web-01/db-shop");
    let t = target("2026-11-26_031500.zip");

    // The index goes first; until its version is delivered it is not a leftover.
    let index = staged(&f, RunId::new(), "index.sqlite", b"SQLite").await;
    f.destination
        .store_index(&index, &t, Delivery::Move)
        .await
        .unwrap();
    assert_eq!(f.destination.remove_orphans(&subdir).await.unwrap(), 0);
    assert!(dir.join("2026-11-26_031500.index.sqlite").exists());

    // A big copy while the cleanup runs over and over.
    let big = vec![7u8; 64 * 1024 * 1024];
    let file = staged(&f, RunId::new(), "v.zip", &big).await;
    let destination = Arc::new(f.destination.clone());
    let cleaner = {
        let (destination, subdir) = (destination.clone(), subdir.clone());
        tokio::spawn(async move {
            let mut removed = 0;
            for _ in 0..400 {
                removed += destination.remove_orphans(&subdir).await.unwrap();
                tokio::task::yield_now().await;
            }
            removed
        })
    };
    let (ctx, _) = recording();
    let stored = destination
        .store(&file, &t, &sha('a'), Delivery::Copy, &ctx)
        .await;
    assert_eq!(cleaner.await.unwrap(), 0, "nothing of the delivery removed");
    stored.unwrap();
    for name in [
        "2026-11-26_031500.zip",
        "2026-11-26_031500.zip.sha256",
        "2026-11-26_031500.index.sqlite",
    ] {
        assert!(dir.join(name).exists(), "{name}");
    }

    // A real leftover still goes, at once.
    std::fs::write(dir.join("crash.zip.partial"), b"x").unwrap();
    assert_eq!(f.destination.remove_orphans(&subdir).await.unwrap(), 1);
}

#[tokio::test]
async fn unmounted_volume_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let volumes = dir.path().join("Volumes");
    std::fs::create_dir_all(&volumes).unwrap();
    let root = volumes.join("Backup SSD/Arka");
    let storage = Arc::new(LocalStorage::new(
        StoreConfig::new(&root)
            .with_staging(dir.path().join("staging"))
            .with_volumes_dir(&volumes),
    ));
    let destination = VolumeDestination::new(storage.clone());
    let staging = LocalStaging::new(storage);
    let status = destination.status().await.unwrap();
    assert!(!status.mounted);
    assert_eq!(status.free.bytes(), 0);
    assert!(matches!(
        destination.free_space().await.unwrap_err(),
        StoreError::Unavailable(_)
    ));
    let run = RunId::new();
    let file = staging.path(run, "v.zip").await.unwrap();
    std::fs::write(&file, b"zip").unwrap();
    let (ctx, _) = recording();
    assert!(matches!(
        destination
            .store(&file, &target("v.zip"), &sha('e'), Delivery::Move, &ctx)
            .await
            .unwrap_err(),
        StoreError::Unavailable(_)
    ));
    assert!(!volumes.join("Backup SSD").exists(), "no fake mount point");

    // The disk is plugged in.
    std::fs::create_dir_all(volumes.join("Backup SSD")).unwrap();
    let status = destination.status().await.unwrap();
    assert!(status.mounted);
    assert!(status.total.bytes() > 0 && status.free.bytes() > 0);
    assert!(destination.free_space().await.unwrap().bytes() > 0);
    destination
        .store(&file, &target("v.zip"), &sha('e'), Delivery::Move, &ctx)
        .await
        .unwrap();
    assert!(root.join(MARKER_FILE).exists());
}

#[tokio::test]
async fn staging_is_private_and_cleaned() {
    let f = fixture();
    let run = RunId::new();
    let dir = f.staging.dir(run).await.unwrap();
    assert_eq!(dir, f.staging_root.join(run.to_string()));
    assert_private(&dir);
    assert_private(&f.staging_root);
    assert_eq!(
        f.staging.path(run, "v.zip").await.unwrap(),
        dir.join("v.zip")
    );
    assert!(f.staging.free_space().await.unwrap().bytes() > 0);

    let mut writer = f.staging.writer(run, "shop.sql").await.unwrap();
    writer.write_all(b"CREATE TABLE t;").await.unwrap();
    writer.close().await.unwrap();
    let mut reader = f.staging.reader(run, "shop.sql").await.unwrap();
    let mut text = String::new();
    reader.read_to_string(&mut text).await.unwrap();
    assert_eq!(text, "CREATE TABLE t;");

    assert!(f.staging.writer(run, "../evil").await.is_err());
    assert!(f.staging.writer(run, "..\\evil").await.is_err());
    assert!(f.staging.path(run, "a/b.zip").await.is_err());
    assert!(matches!(
        f.staging.reader(run, "nope.sql").await.err().unwrap(),
        StoreError::NotFound(_)
    ));
    f.staging.cleanup(run).await.unwrap();
    assert!(!dir.exists());
    f.staging.cleanup(run).await.unwrap(); // idempotent
}

#[tokio::test]
async fn reconfigure_moves_the_root() {
    let f = fixture();
    let other = f.root.with_file_name("Other");
    f.storage
        .reconfigure(StoreConfig::new(&other).with_staging(&f.staging_root));
    let file = staged(&f, RunId::new(), "v.zip", b"zip").await;
    let (ctx, _) = recording();
    f.destination
        .store(&file, &target("v.zip"), &sha('f'), Delivery::Move, &ctx)
        .await
        .unwrap();
    assert!(under(&other, "web-01/db-shop/v.zip").exists());
    assert_eq!(f.destination.status().await.unwrap().root, other);
}

#[test]
fn copy_file_keeps_the_source() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.zip");
    let dst = dir.path().join("b.zip");
    std::fs::write(&src, b"payload").unwrap();
    fs_ops::copy_file(&src, &dst).unwrap();
    assert_eq!(std::fs::read(&src).unwrap(), b"payload");
    assert_eq!(std::fs::read(&dst).unwrap(), b"payload");
    assert!(!fs_ops::with_suffix(&dst, ".arka-copy").exists());
}

#[test]
fn copy_then_rename_moves_across_volumes() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("a.zip.partial");
    let dst = dir.path().join("a.zip");
    std::fs::write(&src, b"payload").unwrap();
    fs_ops::copy_then_rename(&src, &dst).unwrap();
    assert!(!src.exists());
    assert_eq!(std::fs::read(&dst).unwrap(), b"payload");
    assert!(!fs_ops::with_suffix(&dst, ".arka-copy").exists());
    // Missing source: error and no leftovers.
    assert!(fs_ops::copy_then_rename(&src, &dir.path().join("b.zip")).is_err());
    assert!(!dir.path().join("b.zip.arka-copy").exists());
}

#[test]
fn settings_map_to_config() {
    let mut settings = Settings::with_root(PathBuf::from("/Volumes/SSD/Arka"));
    let config = StoreConfig::from_settings(&settings);
    assert_eq!(config.staging_root, default_staging_root());
    #[cfg(unix)]
    assert_eq!(config.volume(), Some(PathBuf::from("/Volumes/SSD")));
    settings.staging_dir = Some(PathBuf::from("/Volumes/SSD/.staging"));
    let config = StoreConfig::from_settings(&settings);
    assert_eq!(config.staging_root, PathBuf::from("/Volumes/SSD/.staging"));
    #[cfg(unix)]
    assert_eq!(StoreConfig::new("/Users/a/ArkaBackups").volume(), None);
}

/// SDD §13: the default folders of each platform.
#[test]
fn default_folders_follow_the_platform() {
    let staging = default_staging_root();
    #[cfg(target_os = "macos")]
    assert!(
        staging.ends_with("Library/Caches/Arka/staging"),
        "{}",
        staging.display()
    );
    #[cfg(windows)]
    {
        let local = PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap());
        assert_eq!(staging, local.join("Arka").join("staging"));
    }
    assert!(staging.ends_with(Path::new("Arka").join("staging")));
    assert_eq!(default_repository_root(), home_dir().join("ArkaBackups"));
}

#[test]
fn repository_paths_use_the_native_separator() {
    let root = PathBuf::from("base");
    assert_eq!(
        native_join(&root, "web-01/db-shop/a.zip"),
        root.join("web-01").join("db-shop").join("a.zip")
    );
    assert_eq!(native_join(&root, ""), root);
}

#[cfg(unix)]
#[test]
fn unix_paths_have_no_drive() {
    assert_eq!(drive_root(Path::new("/Users/ana/ArkaBackups")), None);
}

/// A repository on a drive letter or a share that is not connected is `Unavailable`.
#[cfg(windows)]
#[test]
fn windows_drives_and_shares_are_volumes() {
    assert_eq!(
        drive_root(Path::new(r"E:\Backups\Arka")),
        Some(PathBuf::from(r"E:\"))
    );
    assert_eq!(
        drive_root(Path::new(r"\\nas\share\Arka")),
        Some(PathBuf::from(r"\\nas\share\"))
    );
    assert_eq!(drive_root(Path::new(r"relative\x")), None);
    let config = StoreConfig::new(r"Q:\NoSuchDrive\Arka");
    assert!(!fs_ops::volume_available(&config) || Path::new(r"Q:\").is_dir());
    let home = StoreConfig::new(default_repository_root());
    assert!(
        fs_ops::volume_available(&home),
        "the system drive is mounted"
    );
}
