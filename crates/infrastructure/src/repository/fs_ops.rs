//! Synchronous file-system helpers of the store (always called inside `spawn_blocking`).

use std::ffi::OsString;
use std::fs::{self, DirBuilder};
use std::io;
use std::path::{Path, PathBuf};

use arka_application::ports::StoreError;

use super::StoreConfig;

/// Marker that identifies a repository root (ADR-009).
pub const MARKER_FILE: &str = ".arka-repository.json";

/// Suffix of the temporary file of a cross-volume move.
const COPY_SUFFIX: &str = ".arka-copy";

/// `path` + `suffix` (`a.zip` → `a.zip.partial`).
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut raw: OsString = path.as_os_str().to_owned();
    raw.push(suffix);
    PathBuf::from(raw)
}

/// `io::Error` → `StoreError` with the path as context.
pub(crate) fn io_error(e: &io::Error, path: &Path) -> StoreError {
    let message = format!("{}: {e}", path.display());
    if is_disk_full(e) {
        return StoreError::DiskFull(message);
    }
    match e.kind() {
        io::ErrorKind::NotFound => StoreError::NotFound(message),
        _ => StoreError::Io(message),
    }
}

/// "No space left": `StorageFull` everywhere (`ENOSPC`, `ERROR_DISK_FULL`,
/// `ERROR_HANDLE_DISK_FULL`), plus the quota errors the standard library leaves as `Other`.
fn is_disk_full(e: &io::Error) -> bool {
    if matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    ) {
        return true;
    }
    // ENOSPC (28) and EDQUOT (69 on macOS, 122 on Linux).
    #[cfg(unix)]
    let codes: &[i32] = &[28, 69, 122];
    // ERROR_HANDLE_DISK_FULL (39), ERROR_DISK_FULL (112), ERROR_DISK_QUOTA_EXCEEDED (1295).
    #[cfg(windows)]
    let codes: &[i32] = &[39, 112, 1295];
    #[cfg(not(any(unix, windows)))]
    let codes: &[i32] = &[];
    e.raw_os_error().is_some_and(|code| codes.contains(&code))
}

/// "Different file systems" of a `rename`: `EXDEV` (18) on Unix,
/// `ERROR_NOT_SAME_DEVICE` (17) on Windows (both map to `CrossesDevices`).
fn crosses_devices(e: &io::Error) -> bool {
    #[cfg(unix)]
    let code = 18;
    #[cfg(windows)]
    let code = 17;
    #[cfg(not(any(unix, windows)))]
    let code = -1;
    e.kind() == io::ErrorKind::CrossesDevices || e.raw_os_error() == Some(code)
}

/// `false` when the root lives on an external volume that is not mounted: `/Volumes/<disk>`
/// on macOS, a drive letter or a network share (`E:\`, `\\nas\share\`) that does not
/// exist on Windows. The store never creates a mount point.
pub(crate) fn volume_available(config: &StoreConfig) -> bool {
    config.volume().is_none_or(|volume| volume.is_dir())
}

pub(crate) fn require_volume(config: &StoreConfig) -> Result<(), StoreError> {
    if volume_available(config) {
        Ok(())
    } else {
        Err(StoreError::Unavailable(config.root.display().to_string()))
    }
}

/// The closest existing ancestor (free space of a root that does not exist yet).
pub(crate) fn existing_ancestor(path: &Path) -> PathBuf {
    path.ancestors().find(|p| p.exists()).map_or_else(
        || PathBuf::from(std::path::MAIN_SEPARATOR_STR),
        Path::to_path_buf,
    )
}

/// `(total, available)` bytes of the volume of `path` (`statvfs` on Unix,
/// `GetDiskFreeSpaceExW` on Windows; the available bytes honour user quotas).
pub(crate) fn space(path: &Path) -> Result<(u64, u64), StoreError> {
    let stats = fs4::statvfs(path).map_err(|e| io_error(&e, path))?;
    Ok((stats.total_space(), stats.available_space()))
}

/// Creates `dir` (and missing parents) private to the user and makes `dir` itself private.
///
/// Unix: mode `0700`. Windows: no-op beyond creating the folders. The profile folders
/// (`%USERPROFILE%`, `%LOCALAPPDATA%`) already inherit an ACL that only grants the user,
/// SYSTEM and the administrators; a repository on another drive keeps that drive's ACL.
pub(crate) fn create_private_dirs(dir: &Path) -> Result<(), StoreError> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir).map_err(|e| io_error(&e, dir))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| io_error(&e, dir))?;
    }
    Ok(())
}

/// Creates the root (`0700`) and its marker file if needed.
pub(crate) fn ensure_root(config: &StoreConfig) -> Result<(), StoreError> {
    require_volume(config)?;
    let root = &config.root;
    if !root.is_dir() {
        create_private_dirs(root)?;
    }
    let marker = root.join(MARKER_FILE);
    if marker.exists() {
        return Ok(());
    }
    let content = serde_json::json!({
        "format": "arka-repository",
        "format_version": 1,
        "repository_id": uuid::Uuid::now_v7().to_string(),
        "created_at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        "app_version": env!("CARGO_PKG_VERSION"),
    });
    let text = serde_json::to_string_pretty(&content)
        .map_err(|e| StoreError::Io(format!("repository marker: {e}")))?;
    // A unique temporary name: two first deliveries at once (concurrent runs on a new
    // repository) must not trip over each other's temporary file.
    let tmp = with_suffix(&marker, &format!(".{}.tmp", uuid::Uuid::now_v7().simple()));
    fs::write(&tmp, format!("{text}\n")).map_err(|e| io_error(&e, &tmp))?;
    // A hard link never replaces an existing marker (the first one wins); file systems
    // without hard links (exFAT, FAT32) fall back to a rename.
    let placed = match fs::hard_link(&tmp, &marker) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(_) => fs::rename(&tmp, &marker),
    };
    let _ = fs::remove_file(&tmp);
    if let Err(e) = placed
        && !marker.exists()
    {
        return Err(io_error(&e, &marker));
    }
    tracing::info!(root = %root.display(), "repository initialised");
    Ok(())
}

pub(crate) fn remove_if_exists(path: &Path) -> Result<(), StoreError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(io_error(&e, path)),
    }
}

/// Whether `name` (a file of `dir`) is a leftover: `*.partial`, a temporary sidecar or copy,
/// or a sidecar whose version file does not exist.
fn is_orphan(dir: &Path, name: &str) -> bool {
    name.ends_with(".partial")
        || name.ends_with(".sha256.tmp")
        || name.ends_with(".index.sqlite.tmp")
        || name.ends_with(COPY_SUFFIX)
        || name
            .strip_suffix(".sha256")
            .is_some_and(|zip| !dir.join(zip).exists())
        // An index whose version is gone (or was never delivered).
        || name.strip_suffix(".index.sqlite").is_some_and(|stem| {
            !dir.join(format!("{stem}.zip")).exists()
                && !dir.join(format!("{stem}.zip.age")).exists()
        })
}

/// Removes leftovers of crashed runs in a plan folder: `*.partial`, temporary sidecars and
/// copies, and sidecars whose version file does not exist. A file `in_flight` protects
/// belongs to a delivery going on and stays; a leftover is judged again after asking, so a
/// delivery that ended in between (its version placed) keeps its sidecars. Returns how many.
pub(crate) fn remove_orphans(
    dir: &Path,
    in_flight: &dyn Fn(&str) -> bool,
) -> Result<u32, StoreError> {
    let read = match fs::read_dir(dir) {
        Ok(read) => read,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(io_error(&e, dir)),
    };
    let mut removed = 0u32;
    for entry in read {
        let entry = entry.map_err(|e| io_error(&e, dir))?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if !is_orphan(dir, name) || in_flight(name) || !is_orphan(dir, name) {
            continue;
        }
        if path.is_file() {
            remove_if_exists(&path)?;
            tracing::info!(path = %path.display(), "orphan file removed");
            removed += 1;
        }
    }
    Ok(removed)
}

/// Flushes a directory entry after a rename (Unix). Windows cannot open a directory as a
/// file without `FILE_FLAG_BACKUP_SEMANTICS`, and NTFS journals the rename itself.
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Err(e) = fs::File::open(dir).and_then(|d| d.sync_all()) {
        tracing::debug!(dir = %dir.display(), error = %e, "directory not synced");
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// Moves `src` to `dst`: an atomic `rename` on the same volume; across volumes the file is
/// copied to a temporary name next to `dst`, synced, renamed and only then `src` is removed.
///
/// On Windows `std::fs::rename` is `MoveFileExW(MOVEFILE_REPLACE_EXISTING)`: it replaces an
/// existing `dst` (the callers check that it does not exist first) and fails with
/// `ERROR_NOT_SAME_DEVICE` across volumes, handled like `EXDEV`. Paths longer than
/// `MAX_PATH` work because the standard library adds the `\\?\` prefix itself. A file that
/// was just written may still be open for a moment by the antivirus or the search indexer
/// (sharing violation): the rename is retried a few times ([`rename`]).
pub fn move_file(src: &Path, dst: &Path) -> Result<(), StoreError> {
    match rename(src, dst) {
        Ok(()) => {
            if let Some(parent) = dst.parent() {
                sync_dir(parent);
            }
            Ok(())
        }
        Err(e) if crosses_devices(&e) => copy_then_rename(src, dst),
        Err(e) => Err(io_error(&e, src)),
    }
}

/// `fs::rename`. On Windows a file that was just closed may still be held for a moment by
/// another process (Defender, the search indexer): `ERROR_SHARING_VIOLATION` (32) and
/// `ERROR_ACCESS_DENIED` (5) are retried up to 5 times, 200 ms apart (blocking thread).
pub(crate) fn rename(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut attempt = 0;
        loop {
            match fs::rename(src, dst) {
                Err(e) if matches!(e.raw_os_error(), Some(5 | 32)) && attempt < 5 => {
                    attempt += 1;
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                other => return other,
            }
        }
    }
    #[cfg(not(windows))]
    fs::rename(src, dst)
}

/// Copies `src` to `dst` (temporary name next to `dst`, synced, renamed); `src` stays.
pub(crate) fn copy_file(src: &Path, dst: &Path) -> Result<(), StoreError> {
    copy_into_place(src, dst)
}

/// The cross-volume path of [`move_file`].
pub(crate) fn copy_then_rename(src: &Path, dst: &Path) -> Result<(), StoreError> {
    copy_into_place(src, dst)?;
    remove_if_exists(src)
}

/// Copies `src` to a temporary name next to `dst`, syncs it and renames it to `dst`.
fn copy_into_place(src: &Path, dst: &Path) -> Result<(), StoreError> {
    let tmp = with_suffix(dst, COPY_SUFFIX);
    let result = (|| {
        let copied = fs::copy(src, &tmp).map_err(|e| io_error(&e, &tmp))?;
        // Windows: `FlushFileBuffers` needs a handle with write access (a read-only one
        // fails with "Access is denied").
        fs::OpenOptions::new()
            .write(true)
            .open(&tmp)
            .and_then(|f| f.sync_all())
            .map_err(|e| io_error(&e, &tmp))?;
        let expected = fs::metadata(src).map_err(|e| io_error(&e, src))?.len();
        if copied != expected {
            return Err(StoreError::Io(format!(
                "{}: copied {copied} of {expected} bytes",
                tmp.display()
            )));
        }
        rename(&tmp, dst).map_err(|e| io_error(&e, dst))?;
        if let Some(parent) = dst.parent() {
            sync_dir(parent);
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The SHA-256 of a file, read back from the disk (the check of a transfer). Blocking.
pub(crate) fn sha256_file(path: &Path) -> Result<String, StoreError> {
    let file = std::fs::File::open(path).map_err(|e| io_error(&e, path))?;
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, file);
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf).map_err(|e| io_error(&e, path))?;
        if n == 0 {
            break;
        }
        sha2::Digest::update(&mut hasher, buf.get(..n).unwrap_or_default());
    }
    let digest = sha2::Digest::finalize(hasher);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Renames the repository folder `from` to `to` in place (`MoveDestinationRoot`). `false`
/// when it cannot be a rename: `to` exists and is not empty, one is inside the other, or
/// they are on different file systems (the caller copies instead). Blocking.
pub(crate) fn rename_root(from: &Path, to: &Path) -> Result<bool, StoreError> {
    if from == to || to.starts_with(from) || from.starts_with(to) {
        return Ok(false);
    }
    if !from.exists() {
        return Ok(false);
    }
    if to.exists() {
        let empty = std::fs::read_dir(to)
            .map_err(|e| io_error(&e, to))?
            .next()
            .is_none();
        if !empty {
            return Ok(false);
        }
        std::fs::remove_dir(to).map_err(|e| io_error(&e, to))?;
    }
    if let Some(parent) = to.parent() {
        create_private_dirs(parent)?;
    }
    match std::fs::rename(from, to) {
        Ok(()) => Ok(true),
        // Another file system (EXDEV) or a refusal: copy instead.
        Err(e) => {
            tracing::info!(error = %e, from = %from.display(), to = %to.display(), "root not renamed: copying instead");
            Ok(false)
        }
    }
}

/// The file `name` of the own folder of the repository (`<root>/.arka/<name>`), when the name
/// is valid ([`arka_application::ports::valid_meta_name`]).
pub(crate) fn meta_path(root: &Path, name: &str) -> Result<PathBuf, StoreError> {
    if !arka_application::ports::valid_meta_name(name) {
        return Err(StoreError::Io(format!("invalid file name .arka/{name}")));
    }
    let mut path = root.join(arka_application::ports::META_DIR);
    for part in name.split('/') {
        path.push(part);
    }
    Ok(path)
}

/// Reads `<root>/.arka/<name>` (`None`: it does not exist). Blocking.
pub(crate) fn read_meta(root: &Path, name: &str) -> Result<Option<Vec<u8>>, StoreError> {
    let path = meta_path(root, name)?;
    match fs::read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(&e, &path)),
    }
}

/// Writes `<root>/.arka/<name>` atomically (a temporary name, synced, renamed), private to
/// the user. Blocking.
pub(crate) fn write_meta(root: &Path, name: &str, bytes: &[u8]) -> Result<(), StoreError> {
    let path = meta_path(root, name)?;
    if let Some(dir) = path.parent() {
        create_private_dirs(dir)?;
    }
    let tmp = with_suffix(&path, &format!(".{}.tmp", uuid::Uuid::now_v7().simple()));
    let result = (|| {
        fs::write(&tmp, bytes).map_err(|e| io_error(&e, &tmp))?;
        fs::OpenOptions::new()
            .write(true)
            .open(&tmp)
            .and_then(|f| f.sync_all())
            .map_err(|e| io_error(&e, &tmp))?;
        rename(&tmp, &path).map_err(|e| io_error(&e, &path))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Removes `<root>/.arka/<name>` (absent is fine). Blocking.
pub(crate) fn remove_meta(root: &Path, name: &str) -> Result<(), StoreError> {
    remove_if_exists(&meta_path(root, name)?)
}
