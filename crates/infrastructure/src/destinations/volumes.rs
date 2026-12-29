//! The volumes of this computer ([`VolumeWatcher`], SDD §11.1).
//!
//! [`SystemVolumeWatcher`] polls the mount table every few seconds and keeps a cache of the
//! mounted volumes, so `mounted` and `locate` are cheap; mounts and unmounts are broadcast to
//! every subscriber. Per platform:
//!
//! - **macOS**: `getfsstat` (the mount table, in-process: no `/sbin/mount` every 2 s) and,
//!   once per new mount point, `diskutil info -plist <mount point>` (UUID, name, internal /
//!   removable, file system). Network shares (`smbfs`, `nfs`, `afpfs`) get a stable id
//!   derived from the share URL.
//! - **Linux**: `/proc/mounts` and the `/dev/disk/by-uuid` links.
//! - **Windows**: the drive letters; when they change, `Get-Volume` (PowerShell, JSON) gives
//!   the volume GUID (`\\?\Volume{…}\`), the file system and the drive type.
//!
//! The commands run with fixed arguments (never through a shell) in blocking threads.
//! [`StaticVolumeWatcher`] is the deterministic twin for tests.

#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::Duration;

use arka_application::ports::StoreError;
use arka_application::storage::ports::{VolumeEvent, VolumeInfo, VolumeKind, VolumeWatcher};
use arka_domain::shared::ByteSize;
use arka_domain::storage::{FileSystemKind, VolumeUuid};
use async_trait::async_trait;
use futures::stream::BoxStream;
use sha2::Digest as _;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;

/// How often the mount table is read.
pub const POLL_EVERY: Duration = Duration::from_secs(2);

/// The cache of mounted volumes and the broadcast of their changes (shared by both watchers).
struct Core {
    volumes: RwLock<Vec<VolumeInfo>>,
    events: broadcast::Sender<VolumeEvent>,
}

/// One entry per UUID. The same volume can be mounted twice (a disk image opened twice:
/// `/Volumes/X` and `/Volumes/X 1`, same UUID); listing both made every poll look like a
/// remount and broadcast `Unmounted` + `Mounted` forever. The mount already known wins while
/// it is still there (no spurious event); otherwise the first in path order (stable).
fn one_per_uuid(current: &[VolumeInfo], mut next: Vec<VolumeInfo>) -> Vec<VolumeInfo> {
    next.sort_by(|a, b| a.mount_point.cmp(&b.mount_point));
    let mut out: Vec<VolumeInfo> = Vec::with_capacity(next.len());
    for v in next {
        let known = |m: &VolumeInfo| {
            current
                .iter()
                .any(|c| c.uuid == m.uuid && c.mount_point == m.mount_point)
        };
        match out.iter_mut().find(|o| o.uuid == v.uuid) {
            Some(kept) => {
                if !known(kept) && known(&v) {
                    *kept = v;
                }
            }
            None => out.push(v),
        }
    }
    out
}

impl Core {
    fn new() -> Self {
        let (events, _) = broadcast::channel(64);
        Self {
            volumes: RwLock::new(Vec::new()),
            events,
        }
    }

    fn snapshot(&self) -> Vec<VolumeInfo> {
        self.volumes
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replaces the list and broadcasts what changed (by UUID).
    fn replace(&self, next: Vec<VolumeInfo>) {
        let mut current = self.volumes.write().unwrap_or_else(PoisonError::into_inner);
        let next = one_per_uuid(&current, next);
        let mut events = Vec::new();
        for old in current.iter() {
            if !next.iter().any(|v| v.uuid == old.uuid) {
                events.push(VolumeEvent::Unmounted {
                    uuid: old.uuid.clone(),
                });
            }
        }
        for new in &next {
            match current.iter().find(|v| v.uuid == new.uuid) {
                None => events.push(VolumeEvent::Mounted(new.clone())),
                // Mounted again somewhere else between two polls.
                Some(old) if old.mount_point != new.mount_point => {
                    events.push(VolumeEvent::Unmounted {
                        uuid: old.uuid.clone(),
                    });
                    events.push(VolumeEvent::Mounted(new.clone()));
                }
                Some(_) => {}
            }
        }
        *current = next;
        drop(current);
        for event in events {
            match &event {
                VolumeEvent::Mounted(v) => {
                    tracing::info!(uuid = %v.uuid, name = %v.name, mount = %v.mount_point.display(), "volume mounted");
                }
                VolumeEvent::Unmounted { uuid } => tracing::info!(%uuid, "volume unmounted"),
            }
            // No subscriber is fine.
            let _ = self.events.send(event);
        }
    }

    fn subscribe(&self) -> BoxStream<'static, VolumeEvent> {
        let rx = self.events.subscribe();
        Box::pin(futures::stream::unfold(rx, |mut rx| async move {
            loop {
                match rx.recv().await {
                    Ok(event) => return Some((event, rx)),
                    Err(broadcast::error::RecvError::Lagged(n)) => {
                        tracing::warn!(missed = n, "volume events lagged");
                    }
                    Err(broadcast::error::RecvError::Closed) => return None,
                }
            }
        }))
    }

    fn locate(&self, path: &Path) -> Option<VolumeInfo> {
        locate_in(&self.snapshot(), path)
    }
}

/// The volume with the deepest mount point that contains `path`.
#[must_use]
pub fn locate_in(volumes: &[VolumeInfo], path: &Path) -> Option<VolumeInfo> {
    volumes
        .iter()
        .filter(|v| path.starts_with(&v.mount_point))
        .max_by_key(|v| v.mount_point.components().count())
        .cloned()
}

/// A stable id for a volume the OS gives no UUID to (network shares): a hash of what
/// identifies it.
#[must_use]
pub fn synthetic_uuid(prefix: &str, key: &str) -> Option<VolumeUuid> {
    let digest = sha2::Sha256::digest(key.as_bytes());
    let hex: String = digest.iter().take(8).map(|b| format!("{b:02X}")).collect();
    VolumeUuid::new(format!("{prefix}-{hex}")).ok()
}

// --- System watcher ------------------------------------------------------------------------

/// The watcher of the real volumes (see the module docs).
pub struct SystemVolumeWatcher {
    core: Core,
    /// Per-platform cache (macOS: the `diskutil` answer of each mount point; Windows: the
    /// drive letters and their volumes).
    probe: Arc<Mutex<platform::Probe>>,
}

impl std::fmt::Debug for SystemVolumeWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SystemVolumeWatcher")
            .field("volumes", &self.core.snapshot().len())
            .finish_non_exhaustive()
    }
}

impl SystemVolumeWatcher {
    /// Reads the volumes once and keeps polling every [`POLL_EVERY`] until `shutdown`.
    pub async fn start(shutdown: CancellationToken) -> Arc<Self> {
        // On Linux and the fallback platforms the probe is a unit struct.
        #[allow(clippy::default_constructed_unit_structs)]
        let probe = platform::Probe::default();
        let watcher = Arc::new(Self {
            core: Core::new(),
            probe: Arc::new(Mutex::new(probe)),
        });
        watcher.poll().await;
        let looping = watcher.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(POLL_EVERY);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = tick.tick() => looping.poll().await,
                }
            }
        });
        watcher
    }

    async fn poll(&self) {
        let probe = self.probe.clone();
        match tokio::task::spawn_blocking(move || {
            let mut probe = probe.lock().unwrap_or_else(PoisonError::into_inner);
            platform::scan(&mut probe)
        })
        .await
        {
            Ok(Ok(volumes)) => self.core.replace(volumes),
            Ok(Err(e)) => tracing::debug!(error = %e, "volumes not read"),
            Err(e) => tracing::warn!(error = %e, "volume poll failed"),
        }
    }
}

#[async_trait]
impl VolumeWatcher for SystemVolumeWatcher {
    fn mounted(&self) -> Vec<VolumeInfo> {
        self.core.snapshot()
    }

    fn subscribe(&self) -> BoxStream<'static, VolumeEvent> {
        self.core.subscribe()
    }

    fn locate(&self, path: &Path) -> Option<VolumeInfo> {
        self.core.locate(path)
    }

    async fn eject(&self, volume: &VolumeUuid) -> Result<(), StoreError> {
        let Some(info) = self.core.snapshot().into_iter().find(|v| v.uuid == *volume) else {
            return Ok(());
        };
        if info.is_system {
            return Err(StoreError::Unavailable(
                "the system volume cannot be ejected".into(),
            ));
        }
        let mount = info.mount_point.clone();
        tokio::task::spawn_blocking(move || platform::eject(&mount))
            .await
            .map_err(|e| StoreError::Io(format!("eject failed: {e}")))??;
        self.poll().await;
        Ok(())
    }

    async fn refresh(&self) {
        self.poll().await;
    }
}

// --- Static watcher (tests) -----------------------------------------------------------------

/// A watcher whose volumes are mounted and unmounted by hand (tests, the app e2e).
pub struct StaticVolumeWatcher {
    core: Core,
}

impl Default for StaticVolumeWatcher {
    fn default() -> Self {
        Self { core: Core::new() }
    }
}

impl std::fmt::Debug for StaticVolumeWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StaticVolumeWatcher")
            .finish_non_exhaustive()
    }
}

impl StaticVolumeWatcher {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Mounts (or re-mounts elsewhere) a volume: `Mounted` is broadcast.
    pub fn mount(&self, volume: VolumeInfo) {
        let mut next: Vec<VolumeInfo> = self
            .core
            .snapshot()
            .into_iter()
            .filter(|v| v.uuid != volume.uuid)
            .collect();
        next.push(volume);
        self.core.replace(next);
    }

    /// Unmounts a volume: `Unmounted` is broadcast.
    pub fn unmount(&self, uuid: &VolumeUuid) {
        let next = self
            .core
            .snapshot()
            .into_iter()
            .filter(|v| v.uuid != *uuid)
            .collect();
        self.core.replace(next);
    }

    /// A volume mounted at `mount_point` (a temporary folder in tests).
    #[must_use]
    pub fn volume(
        uuid: &str,
        name: &str,
        mount_point: &Path,
        kind: VolumeKind,
    ) -> Option<VolumeInfo> {
        Some(VolumeInfo {
            uuid: VolumeUuid::new(uuid).ok()?,
            name: name.to_owned(),
            mount_point: mount_point.to_path_buf(),
            kind,
            file_system: FileSystemKind::ExFat,
            total: ByteSize::new(64_000_000_000),
            free: ByteSize::new(32_000_000_000),
            read_only: false,
            is_system: false,
        })
    }
}

#[async_trait]
impl VolumeWatcher for StaticVolumeWatcher {
    fn mounted(&self) -> Vec<VolumeInfo> {
        self.core.snapshot()
    }

    fn subscribe(&self) -> BoxStream<'static, VolumeEvent> {
        self.core.subscribe()
    }

    fn locate(&self, path: &Path) -> Option<VolumeInfo> {
        self.core.locate(path)
    }

    async fn eject(&self, volume: &VolumeUuid) -> Result<(), StoreError> {
        self.unmount(volume);
        Ok(())
    }

    async fn refresh(&self) {}
}

// --- Parsers (pure, tested on every platform) ----------------------------------------------

/// A line of the mount table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEntry {
    pub device: String,
    pub mount_point: PathBuf,
    pub fs_type: String,
    pub read_only: bool,
}

/// macOS `mount` output: `/dev/disk4s1 on /Volumes/KINGSTON (msdos, local, nodev)`.
#[must_use]
pub fn parse_bsd_mount(output: &str) -> Vec<MountEntry> {
    output
        .lines()
        .filter_map(|line| {
            let (left, options) = line.rsplit_once(" (")?;
            let (device, mount) = left.split_once(" on ")?;
            let options = options.trim_end_matches(')');
            let mut parts = options.split(',').map(str::trim);
            let fs_type = parts.next()?.to_owned();
            let read_only = options.split(',').any(|o| o.trim() == "read-only");
            Some(MountEntry {
                device: device.to_owned(),
                mount_point: PathBuf::from(mount),
                fs_type,
                read_only,
            })
        })
        .collect()
}

/// Linux `/proc/mounts`: `device mount fstype options 0 0` (spaces escaped as `\040`).
#[must_use]
pub fn parse_proc_mounts(content: &str) -> Vec<MountEntry> {
    fn unescape(raw: &str) -> String {
        raw.replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\134", "\\")
    }
    content
        .lines()
        .filter_map(|line| {
            let mut f = line.split_whitespace();
            let device = unescape(f.next()?);
            let mount = unescape(f.next()?);
            let fs_type = f.next()?.to_owned();
            let options = f.next().unwrap_or_default();
            Some(MountEntry {
                device,
                mount_point: PathBuf::from(mount),
                fs_type,
                read_only: options.split(',').any(|o| o == "ro"),
            })
        })
        .collect()
}

/// File systems reached through the network.
#[must_use]
pub fn is_network_fs(fs_type: &str) -> bool {
    matches!(
        fs_type.to_lowercase().as_str(),
        "smbfs" | "cifs" | "smb3" | "nfs" | "nfs4" | "afpfs" | "webdav" | "sshfs" | "fuse.sshfs"
    )
}

/// Check if a path looks like a UNC network path (starts with two backslashes).
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub fn is_unc_path(path: &str) -> bool {
    path.starts_with('\\') && path.as_bytes().get(1) == Some(&b'\\')
}

/// A stable key from a UNC path (for matching one volume to another with the same share).
/// Normalises: lowercases, converts both separators to `\\`, removes trailing slashes.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub fn unc_key(path: &str) -> String {
    let trimmed = path.trim_end_matches(['/', '\\']);
    let mut out = String::new();
    let mut first = true;
    for ch in trimmed.chars() {
        if ch == '\\' || ch == '/' {
            if !first {
                out.push('\\');
            }
            first = false;
        } else if ch.is_ascii_alphabetic()
            || ch.is_ascii_digit()
            || ch == '.'
            || ch == '-'
            || ch == '_'
            || ch == ':'
            || ch == '+'
            || ch == '@'
            || ch == '$'
            || ch == '!'
            || ch == '('
            || ch == ')'
            || ch == '^'
            || ch == '='
            || ch == ','
            || ch == ';'
            || ch == '~'
            || ch == '`'
        {
            out.push(ch.to_ascii_lowercase());
        }
    }
    out
}

/// A record of a network drive obtained from the `net use` output (Windows).
#[cfg(any(target_os = "windows", test))]
#[derive(Debug, Clone)]
pub struct NetworkDriveRecord {
    /// The local drive letter (e.g., `'Z'`), or `None` if no letter is assigned.
    pub letter: Option<char>,
    /// The UNC path (e.g., `\\nas\backups`).
    pub unc_path: String,
    /// Whether the connection is currently active (`OK`).
    pub connected: bool,
}

/// Parse the output of `net use`: data rows contain a UNC path; the status is the first
/// token (`OK` = connected) and the local drive letter, if any, is a two-character token
/// ending with `:`.
#[cfg(any(target_os = "windows", test))]
#[must_use]
pub fn parse_net_use(output: &str) -> Vec<NetworkDriveRecord> {
    let mut records = Vec::new();
    for line in output.lines() {
        let t = line.trim();
        if let Some(start) = t.find("\\\\") {
            let after = &t[start..];
            let end = after.find(char::is_whitespace).unwrap_or(after.len());
            let unc = &after[..end];
            if unc.starts_with("\\\\") && unc.len() >= 2 {
                let before = &t[..start];
                let parts: Vec<&str> = before.split_whitespace().collect();
                let connected = parts.first().is_some_and(|s| s.eq_ignore_ascii_case("ok"));
                let letter = parts.iter().find_map(|p| {
                    if p.len() == 2 && p.ends_with(':') {
                        p.chars().next()
                    } else {
                        None
                    }
                });
                records.push(NetworkDriveRecord {
                    letter,
                    unc_path: unc.to_owned(),
                    connected,
                });
            }
        }
    }
    records
}

/// What `diskutil info -plist` says of a volume.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskutilInfo {
    pub uuid: Option<String>,
    pub name: Option<String>,
    pub fs_type: Option<String>,
    pub internal: bool,
    pub removable: bool,
    pub writable: bool,
    pub bus: Option<String>,
}

impl DiskutilInfo {
    #[must_use]
    pub fn kind(&self) -> VolumeKind {
        if self.removable {
            VolumeKind::Removable
        } else if self.internal {
            VolumeKind::Internal
        } else {
            VolumeKind::External
        }
    }
}

/// Parses the plist of `diskutil info -plist`.
#[cfg(target_os = "macos")]
pub fn parse_diskutil_plist(xml: &[u8]) -> Result<DiskutilInfo, String> {
    let value = plist::Value::from_reader_xml(xml).map_err(|e| e.to_string())?;
    let dict = value
        .as_dictionary()
        .ok_or_else(|| "not a dictionary".to_owned())?;
    let text = |k: &str| {
        dict.get(k)
            .and_then(plist::Value::as_string)
            .map(str::to_owned)
            .filter(|s| !s.is_empty())
    };
    let flag = |k: &str| dict.get(k).and_then(plist::Value::as_boolean);
    let removable = flag("RemovableMedia")
        .or_else(|| flag("Removable"))
        .unwrap_or(false)
        || text("RemovableMediaOrExternalDevice").is_some_and(|v| v == "Removable");
    Ok(DiskutilInfo {
        uuid: text("VolumeUUID").or_else(|| text("DiskUUID")),
        name: text("VolumeName"),
        fs_type: text("FilesystemType"),
        internal: flag("Internal").unwrap_or(false),
        removable,
        writable: flag("WritableVolume").unwrap_or(true),
        bus: text("BusProtocol"),
    })
}

/// A volume of `Get-Volume` (Windows).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsVolume {
    pub letter: char,
    pub label: String,
    pub file_system: String,
    pub kind: VolumeKind,
    pub guid: String,
    pub total: u64,
    pub free: u64,
}

/// Parses `Get-Volume | Select-Object … | ConvertTo-Json` (one object or an array; the drive
/// type as a name or as its number).
#[must_use]
pub fn parse_get_volume(json: &str) -> Vec<WindowsVolume> {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(json) else {
        return Vec::new();
    };
    let items = match value {
        serde_json::Value::Array(items) => items,
        other => vec![other],
    };
    items
        .iter()
        .filter_map(|v| {
            let letter = match v.get("DriveLetter")? {
                serde_json::Value::String(s) => s.chars().next()?,
                serde_json::Value::Number(n) => char::from_u32(u32::try_from(n.as_u64()?).ok()?)?,
                _ => return None,
            };
            let kind = match v.get("DriveType") {
                Some(serde_json::Value::String(s)) => match s.as_str() {
                    "Removable" => VolumeKind::Removable,
                    "Network" | "Remote" => VolumeKind::Network,
                    _ => VolumeKind::Internal,
                },
                Some(serde_json::Value::Number(n)) => match n.as_u64() {
                    Some(2) => VolumeKind::Removable,
                    Some(4) => VolumeKind::Network,
                    _ => VolumeKind::Internal,
                },
                _ => VolumeKind::Internal,
            };
            let guid = v
                .get("UniqueId")?
                .as_str()?
                .trim_start_matches("\\\\?\\Volume")
                .trim_end_matches('\\')
                .trim_matches(|c| c == '{' || c == '}')
                .to_owned();
            Some(WindowsVolume {
                letter,
                label: v
                    .get("FileSystemLabel")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                file_system: v
                    .get("FileSystem")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                kind,
                guid,
                total: v
                    .get("Size")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
                free: v
                    .get("SizeRemaining")
                    .and_then(serde_json::Value::as_u64)
                    .unwrap_or(0),
            })
        })
        .collect()
}

/// `(total, available)` of a mount point (0 if it cannot be read).
#[cfg_attr(not(any(target_os = "macos", target_os = "linux")), allow(dead_code))]
fn space_of(path: &Path) -> (u64, u64) {
    fs4::statvfs(path).map_or((0, 0), |s| (s.total_space(), s.available_space()))
}

/// Runs a program with fixed arguments and returns its standard output.
#[allow(dead_code)]
fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let output = arka_engines::process::std_command(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program}: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

// --- Platforms -----------------------------------------------------------------------------

#[cfg(target_os = "macos")]
mod platform {
    use super::{
        DiskutilInfo, HashMap, MountEntry, Path, PathBuf, StoreError, VolumeInfo, VolumeKind,
        is_network_fs, parse_bsd_mount, parse_diskutil_plist, run, space_of, synthetic_uuid,
    };
    use arka_domain::shared::ByteSize;
    use arka_domain::storage::{FileSystemKind, VolumeUuid};

    /// The `diskutil` answer of each mount point (asked once while it stays mounted).
    #[derive(Default)]
    pub(super) struct Probe {
        known: HashMap<PathBuf, (String, DiskutilInfo)>,
    }

    pub(super) fn scan(probe: &mut Probe) -> Result<Vec<VolumeInfo>, String> {
        // `getfsstat` reads the table in-process (no `/sbin/mount` process every 2 s); the
        // command is only the fallback if the FFI is not available.
        let entries: Vec<MountEntry> = match arka_platform::mount_table() {
            Some(table) => table
                .into_iter()
                .map(|entry| MountEntry {
                    device: entry.device,
                    mount_point: PathBuf::from(entry.mount_point),
                    fs_type: entry.fs_type,
                    read_only: entry.read_only,
                })
                .collect(),
            None => {
                let table = run("/sbin/mount", &[])?;
                parse_bsd_mount(&table)
            }
        }
        .into_iter()
        .filter(|e| e.mount_point == Path::new("/") || e.mount_point.starts_with("/Volumes"))
        .collect();
        probe.known.retain(|mount, (device, _)| {
            entries
                .iter()
                .any(|e| &e.mount_point == mount && &e.device == device)
        });
        let mut out = Vec::new();
        for entry in entries {
            if let Some(info) = volume_of(probe, &entry) {
                out.push(info);
            }
        }
        Ok(out)
    }

    fn volume_of(probe: &mut Probe, entry: &MountEntry) -> Option<VolumeInfo> {
        let (total, free) = space_of(&entry.mount_point);
        let name = entry.mount_point.file_name().map_or_else(
            || "Macintosh HD".to_owned(),
            |n| n.to_string_lossy().into_owned(),
        );
        let is_system = entry.mount_point == Path::new("/");
        if is_network_fs(&entry.fs_type) {
            return Some(VolumeInfo {
                uuid: synthetic_uuid("NET", &entry.device)?,
                name,
                mount_point: entry.mount_point.clone(),
                kind: VolumeKind::Network,
                file_system: FileSystemKind::detect(&entry.fs_type),
                total: ByteSize::new(total),
                free: ByteSize::new(free),
                read_only: entry.read_only,
                is_system: false,
            });
        }
        if !entry.device.starts_with("/dev/") {
            return None;
        }
        let info = match probe.known.get(&entry.mount_point) {
            Some((_, info)) => info.clone(),
            None => {
                let mount = entry.mount_point.to_string_lossy().into_owned();
                let xml = run("/usr/sbin/diskutil", &["info", "-plist", &mount]).ok()?;
                let info = parse_diskutil_plist(xml.as_bytes()).ok()?;
                probe.known.insert(
                    entry.mount_point.clone(),
                    (entry.device.clone(), info.clone()),
                );
                info
            }
        };
        let uuid = match &info.uuid {
            Some(raw) => VolumeUuid::new(raw).ok()?,
            None => synthetic_uuid("VOL", &format!("{name}|{total}"))?,
        };
        Some(VolumeInfo {
            uuid,
            name: info.name.clone().unwrap_or(name),
            mount_point: entry.mount_point.clone(),
            kind: if is_system {
                VolumeKind::Internal
            } else {
                info.kind()
            },
            file_system: FileSystemKind::detect(info.fs_type.as_deref().unwrap_or(&entry.fs_type)),
            total: ByteSize::new(total),
            free: ByteSize::new(free),
            read_only: (entry.read_only && !is_system) || !info.writable,
            is_system,
        })
    }

    pub(super) fn eject(mount: &Path) -> Result<(), StoreError> {
        let mount = mount.to_string_lossy().into_owned();
        run("/usr/sbin/diskutil", &["eject", &mount])
            .map(drop)
            .map_err(StoreError::Io)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::{
        HashMap, Path, PathBuf, StoreError, VolumeInfo, VolumeKind, is_network_fs,
        parse_proc_mounts, run, space_of, synthetic_uuid,
    };
    use arka_domain::shared::ByteSize;
    use arka_domain::storage::{FileSystemKind, VolumeUuid};

    #[derive(Default)]
    pub(super) struct Probe;

    /// `/dev/sdb1` → its UUID, from `/dev/disk/by-uuid`.
    fn uuids() -> HashMap<PathBuf, String> {
        let mut out = HashMap::new();
        if let Ok(read) = std::fs::read_dir("/dev/disk/by-uuid") {
            for entry in read.filter_map(Result::ok) {
                if let Ok(target) = std::fs::canonicalize(entry.path()) {
                    out.insert(target, entry.file_name().to_string_lossy().into_owned());
                }
            }
        }
        out
    }

    pub(super) fn scan(_probe: &mut Probe) -> Result<Vec<VolumeInfo>, String> {
        let content = std::fs::read_to_string("/proc/mounts").map_err(|e| e.to_string())?;
        let ids = uuids();
        let mut out = Vec::new();
        for e in parse_proc_mounts(&content) {
            let network = is_network_fs(&e.fs_type);
            let removable_root = ["/media/", "/run/media/", "/mnt/"]
                .iter()
                .any(|p| e.mount_point.starts_with(p));
            let is_system = e.mount_point == Path::new("/");
            if !(network || removable_root || is_system) {
                continue;
            }
            let device =
                std::fs::canonicalize(&e.device).unwrap_or_else(|_| PathBuf::from(&e.device));
            let uuid = match ids.get(&device) {
                Some(raw) => VolumeUuid::new(raw).ok(),
                None => synthetic_uuid(if network { "NET" } else { "VOL" }, &e.device),
            };
            let Some(uuid) = uuid else { continue };
            let (total, free) = space_of(&e.mount_point);
            out.push(VolumeInfo {
                uuid,
                name: e
                    .mount_point
                    .file_name()
                    .map_or_else(|| "/".to_owned(), |n| n.to_string_lossy().into_owned()),
                mount_point: e.mount_point.clone(),
                kind: if network {
                    VolumeKind::Network
                } else if is_system {
                    VolumeKind::Internal
                } else {
                    VolumeKind::Removable
                },
                file_system: FileSystemKind::detect(&e.fs_type),
                total: ByteSize::new(total),
                free: ByteSize::new(free),
                read_only: e.read_only,
                is_system,
            });
        }
        Ok(out)
    }

    pub(super) fn eject(mount: &Path) -> Result<(), StoreError> {
        let mount = mount.to_string_lossy().into_owned();
        run("umount", &[&mount]).map(drop).map_err(StoreError::Io)
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use super::{
        Path, PathBuf, StoreError, VolumeInfo, VolumeKind, WindowsVolume, is_unc_path,
        parse_get_volume, parse_net_use, run, synthetic_uuid, unc_key,
    };
    use arka_domain::shared::ByteSize;
    use arka_domain::storage::{FileSystemKind, VolumeUuid};

    /// The drive letters seen last time and their volumes (`Get-Volume` only runs when the
    /// letters change: it takes a while to start).
    #[derive(Default)]
    pub(super) struct Probe {
        letters: Vec<char>,
        volumes: Vec<WindowsVolume>,
    }

    const SCRIPT: &str = "Get-Volume | Where-Object DriveLetter | Select-Object DriveLetter,FileSystemLabel,FileSystem,DriveType,UniqueId,Size,SizeRemaining | ConvertTo-Json -Compress";

    pub(super) fn scan(probe: &mut Probe) -> Result<Vec<VolumeInfo>, String> {
        // 1. Volumes with a drive letter (Get-Volume): the existing behaviour.
        let letters: Vec<char> = ('A'..='Z')
            .filter(|l| Path::new(&format!("{l}:\\")).exists())
            .collect();
        if letters != probe.letters {
            let json = run(
                "powershell.exe",
                &["-NoProfile", "-NonInteractive", "-Command", SCRIPT],
            )?;
            probe.volumes = parse_get_volume(&json);
            probe.letters = letters;
        }
        let system = std::env::var("SystemDrive")
            .ok()
            .and_then(|d| d.chars().next())
            .unwrap_or('C');
        let mut volumes: Vec<VolumeInfo> = probe
            .volumes
            .iter()
            .filter_map(|v| {
                let mount = PathBuf::from(format!("{}:\\", v.letter));
                let (total, free) = fs4::statvfs(&mount).map_or((v.total, v.free), |s| {
                    (s.total_space(), s.available_space())
                });
                Some(VolumeInfo {
                    uuid: VolumeUuid::new(&v.guid).ok()?,
                    name: if v.label.is_empty() {
                        format!("{}:", v.letter)
                    } else {
                        v.label.clone()
                    },
                    mount_point: mount,
                    kind: v.kind,
                    file_system: FileSystemKind::detect(&v.file_system),
                    total: ByteSize::new(total),
                    free: ByteSize::new(free),
                    read_only: false,
                    is_system: v.letter.eq_ignore_ascii_case(&system),
                })
            })
            .collect();

        // 2. Network drives without a volume GUID (mapped drives, SDD §11.1).
        // `net use` lists every mapped network drive with its UNC path and its status.
        let output = run("net", &["use"]).unwrap_or_default();
        let records = parse_net_use(&output);
        // A network drive whose UNC is already a volume is kept once.
        let known: std::collections::HashSet<String> = volumes
            .iter()
            .filter(|v| is_unc_path(&v.mount_point.to_string_lossy()))
            .map(|v| unc_key(&v.mount_point.to_string_lossy()))
            .collect();
        for rec in &records {
            if !rec.connected {
                tracing::debug!(
                    drive = ?rec.letter,
                    unc = %rec.unc_path,
                    "network drive is disconnected"
                );
                continue;
            }
            if known.contains(&unc_key(&rec.unc_path)) {
                continue;
            }
            let mount_point = if let Some(letter) = rec.letter {
                PathBuf::from(format!("{letter}:\\"))
            } else {
                PathBuf::from(&rec.unc_path)
            };
            let (total, free) = match rec.letter {
                Some(letter) => {
                    let mount = PathBuf::from(format!("{letter}:\\"));
                    fs4::statvfs(&mount).map_or((0, 0), |s| (s.total_space(), s.available_space()))
                }
                None => (0, 0),
            };
            let name = rec
                .unc_path
                .rsplit('\\')
                .next()
                .map_or_else(|| "Network".to_owned(), str::to_owned);
            if let Some(info) = synthetic_uuid("NET", &rec.unc_path) {
                volumes.push(VolumeInfo {
                    uuid: info,
                    name,
                    mount_point,
                    kind: VolumeKind::Network,
                    file_system: FileSystemKind::Ntfs,
                    total: ByteSize::new(total),
                    free: ByteSize::new(free),
                    read_only: false,
                    is_system: false,
                });
            }
        }
        Ok(volumes)
    }

    pub(super) fn eject(mount: &Path) -> Result<(), StoreError> {
        let drive = mount.to_string_lossy().trim_end_matches('\\').to_owned();
        let script = format!(
            "(New-Object -ComObject Shell.Application).Namespace(17).ParseName('{drive}').InvokeVerb('Eject')"
        );
        run(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-Command", &script],
        )
        .map(drop)
        .map_err(StoreError::Io)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod platform {
    use super::{Path, StoreError, VolumeInfo};

    #[derive(Default)]
    pub(super) struct Probe;

    pub(super) fn scan(_probe: &mut Probe) -> Result<Vec<VolumeInfo>, String> {
        Ok(Vec::new())
    }

    pub(super) fn eject(_mount: &Path) -> Result<(), StoreError> {
        Err(StoreError::Unavailable(
            "eject is not supported here".into(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use futures::StreamExt;

    use super::*;

    fn volume(uuid: &str, mount: &str) -> VolumeInfo {
        StaticVolumeWatcher::volume(uuid, "x", Path::new(mount), VolumeKind::Removable).unwrap()
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn bsd_mount_table() {
        let table = "/dev/disk3s1s1 on / (apfs, sealed, local, read-only, journaled)\n\
                     /dev/disk4s1 on /Volumes/KINGSTON (msdos, local, nodev, nosuid, noowners)\n\
                     //ana@nas._smb._tcp.local/backups on /Volumes/backups (smbfs, nodev, nosuid, mounted by ana)\n\
                     /dev/disk5s2 on /Volumes/Backup SSD (apfs, local, nodev, nosuid, journaled)\n";
        let entries = parse_bsd_mount(table);
        assert_eq!(entries.len(), 4);
        assert!(entries[0].read_only);
        assert_eq!(entries[1].fs_type, "msdos");
        assert_eq!(entries[1].mount_point, PathBuf::from("/Volumes/KINGSTON"));
        assert!(is_network_fs(&entries[2].fs_type));
        assert_eq!(entries[3].mount_point, PathBuf::from("/Volumes/Backup SSD"));
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn proc_mounts() {
        let content = "/dev/sda2 / ext4 rw,relatime 0 0\n\
                       /dev/sdb1 /media/ana/FOTOS\\040USB vfat ro,nosuid 0 0\n\
                       //nas/backups /mnt/nas cifs rw 0 0\n";
        let entries = parse_proc_mounts(content);
        assert_eq!(
            entries[1].mount_point,
            PathBuf::from("/media/ana/FOTOS USB")
        );
        assert!(entries[1].read_only);
        assert_eq!(
            FileSystemKind::detect(&entries[1].fs_type),
            FileSystemKind::Fat32
        );
        assert!(is_network_fs(&entries[2].fs_type));
    }

    #[test]
    fn get_volume_json() {
        let json = r#"[{"DriveLetter":"C","FileSystemLabel":"","FileSystem":"NTFS","DriveType":3,"UniqueId":"\\\\?\\Volume{aaaa-1111}\\","Size":500,"SizeRemaining":100},
                       {"DriveLetter":"E","FileSystemLabel":"KINGSTON","FileSystem":"FAT32","DriveType":"Removable","UniqueId":"\\\\?\\Volume{bbbb-2222}\\","Size":64,"SizeRemaining":32}]"#;
        let v = parse_get_volume(json);
        assert_eq!(v.len(), 2);
        assert_eq!(v[0].guid, "aaaa-1111");
        assert_eq!(v[0].kind, VolumeKind::Internal);
        assert_eq!(v[1].kind, VolumeKind::Removable);
        assert_eq!(v[1].letter, 'E');
        assert_eq!(VolumeUuid::new(&v[1].guid).unwrap().as_str(), "BBBB-2222");
        let single = r#"{"DriveLetter":"F","FileSystem":"exFAT","DriveType":2,"UniqueId":"\\\\?\\Volume{cc}\\"}"#;
        assert_eq!(parse_get_volume(single)[0].kind, VolumeKind::Removable);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn diskutil_plist() {
        let xml = br#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>BusProtocol</key><string>USB</string>
<key>FilesystemType</key><string>msdos</string>
<key>Internal</key><false/>
<key>RemovableMedia</key><true/>
<key>VolumeName</key><string>KINGSTON</string>
<key>VolumeUUID</key><string>0E239BC6-F960-3107-89CF-1C97F78BB46B</string>
<key>WritableVolume</key><true/>
</dict></plist>"#;
        let info = parse_diskutil_plist(xml).unwrap();
        assert_eq!(info.kind(), VolumeKind::Removable);
        assert_eq!(info.name.as_deref(), Some("KINGSTON"));
        assert_eq!(
            FileSystemKind::detect(info.fs_type.as_deref().unwrap()),
            FileSystemKind::Fat32
        );
        assert!(VolumeUuid::new(info.uuid.unwrap()).is_ok());
        let ssd = DiskutilInfo {
            internal: false,
            ..DiskutilInfo::default()
        };
        assert_eq!(ssd.kind(), VolumeKind::External);
    }

    #[test]
    fn locate_picks_the_deepest_mount_point() {
        let volumes = vec![volume("ROOT", "/"), volume("USB", "/Volumes/USB")];
        let found = locate_in(&volumes, Path::new("/Volumes/USB/Fotos")).unwrap();
        assert_eq!(found.uuid.as_str(), "USB");
        assert_eq!(
            locate_in(&volumes, Path::new("/Users/ana"))
                .unwrap()
                .uuid
                .as_str(),
            "ROOT"
        );
        assert!(
            synthetic_uuid("NET", "//nas/x")
                .unwrap()
                .as_str()
                .starts_with("NET-")
        );
    }

    #[tokio::test]
    async fn static_watcher_broadcasts_mounts_and_unmounts() {
        let watcher = StaticVolumeWatcher::new();
        let mut events = watcher.subscribe();
        watcher.mount(volume("USB", "/Volumes/USB"));
        // Mounted again elsewhere: unmount + mount.
        watcher.mount(volume("USB", "/Volumes/USB 1"));
        watcher.unmount(&VolumeUuid::new("USB").unwrap());
        let mut names = Vec::new();
        for _ in 0..4 {
            names.push(match events.next().await.unwrap() {
                VolumeEvent::Mounted(v) => format!("mounted {}", v.mount_point.display()),
                VolumeEvent::Unmounted { uuid } => format!("unmounted {uuid}"),
            });
        }
        assert_eq!(
            names,
            [
                "mounted /Volumes/USB",
                "unmounted USB",
                "mounted /Volumes/USB 1",
                "unmounted USB"
            ]
        );
        assert!(watcher.mounted().is_empty());
        watcher.mount(volume("USB", "/Volumes/USB"));
        watcher
            .eject(&VolumeUuid::new("USB").unwrap())
            .await
            .unwrap();
        assert!(watcher.mounted().is_empty());
    }

    #[test]
    fn a_volume_mounted_twice_is_listed_once_and_never_flaps() {
        let core = Core::new();
        let mut rx = core.events.subscribe();
        let both = || {
            vec![
                volume("IMG", "/Volumes/Arka Git 1"),
                volume("IMG", "/Volumes/Arka Git"),
            ]
        };
        core.replace(both());
        assert_eq!(core.snapshot().len(), 1);
        assert_eq!(
            core.snapshot()[0].mount_point,
            Path::new("/Volumes/Arka Git")
        );
        assert!(matches!(rx.try_recv().unwrap(), VolumeEvent::Mounted(_)));
        // Every later poll with the same two mounts: nothing changes, nothing is broadcast.
        for _ in 0..10 {
            core.replace(both());
        }
        assert!(rx.try_recv().is_err(), "no event while nothing changes");
        // The kept mount goes away: the other one takes over (one remount).
        core.replace(vec![volume("IMG", "/Volumes/Arka Git 1")]);
        assert!(matches!(
            rx.try_recv().unwrap(),
            VolumeEvent::Unmounted { .. }
        ));
        assert!(matches!(rx.try_recv().unwrap(), VolumeEvent::Mounted(_)));
        core.replace(both());
        assert!(
            rx.try_recv().is_err(),
            "the known mount stays while it is there"
        );
    }

    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn the_system_watcher_sees_the_system_volume() {
        let shutdown = CancellationToken::new();
        let watcher = SystemVolumeWatcher::start(shutdown.clone()).await;
        let volumes = watcher.mounted();
        assert!(volumes.iter().any(|v| v.is_system), "{volumes:?}");
        assert!(watcher.locate(Path::new("/Users")).is_some());
        shutdown.cancel();
    }

    #[test]
    fn unc_paths_are_detected() {
        assert!(is_unc_path("\\\\server\\share"));
        assert!(is_unc_path("\\\\server"));
        assert!(!is_unc_path("\\server"));
        assert!(!is_unc_path("/Volumes/USB"));
        assert!(!is_unc_path("C:\\"));
    }

    #[test]
    fn unc_keys_are_normalised() {
        assert_eq!(unc_key("\\\\Server\\Share"), unc_key("\\\\server\\share"));
        assert_eq!(unc_key("\\\\Server\\Share"), "\\server\\share");
        assert_eq!(unc_key("\\\\Server\\Share\\"), "\\server\\share");
        assert_eq!(unc_key("\\\\Server/Share"), "\\server\\share");
        assert!(unc_key("").is_empty());
    }

    #[test]
    fn net_use_output_is_parsed() {
        let output = r#"New connections will be remembered.

Status       Local     Remote                    Network
-------------------------------------------------------------------------------
OK           Z:        \\nas\backups             Microsoft Windows Network
Disconnected Q:        \\oldshare                Microsoft Windows Network
The command completed successfully."#;
        let records = parse_net_use(output);
        assert_eq!(records.len(), 2);
        let z = &records[0];
        assert_eq!(z.letter, Some('Z'));
        assert_eq!(z.unc_path, "\\\\nas\\backups");
        assert!(z.connected);
        let q = &records[1];
        assert_eq!(q.letter, Some('Q'));
        assert_eq!(q.unc_path, "\\\\oldshare");
        assert!(!q.connected);
    }
}
