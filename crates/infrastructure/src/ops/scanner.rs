//! [`RepositoryScanner`] over the repository of a volume (RF-25): walks
//! `<server>/<plan>/<version>.zip` and describes every version from its sidecar index
//! (`<version>.index.sqlite`, SDD §12.3) or, without one, from the `manifest.json` inside the
//! zip and its `.sha256`. A version without `.sha256` gets its SHA-256 computed.
//!
//! The description of one version ([`describe`]) is shared with the destinations that are
//! walked from afar (SFTP and FTP without a catalog): they bring its files to a private
//! temporary folder first.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use arka_application::ops::ports::{
    RepositoryScan, RepositoryScanner, ScanOrigin, ScannedVersion, UnreadableFile,
};
use arka_application::ports::{IndexMeta, StoreError, index_sidecar_name};
use arka_domain::catalog::{ContentsSummary, RepositoryPath};
use arka_domain::shared::{ByteSize, Sha256};
use arka_domain::tasks::SourceKind;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::Row;

use crate::execution::{manifest_contents, manifest_u64};
use crate::repository::VolumeDestination;
use crate::version_index::{close_index, open_index, read_index_meta};

/// Biggest `manifest.json` read.
const MAX_MANIFEST: u64 = 64 * 1024 * 1024;

/// A zip found on disk, before reading it.
struct Found {
    relative: String,
    path: PathBuf,
    size: u64,
}

/// Why an encrypted copy without an entry in the catalog cannot be described.
pub(crate) const SEALED_WITHOUT_CATALOG: &str =
    "copia cifrada sin descripción en .arka/catalog.json";

/// `.zip`, and `.zip.age` (an encrypted copy, SDD §16.1); never a hidden file.
pub(crate) fn is_version_file(name: &str) -> bool {
    !name.starts_with('.')
        && (Path::new(name)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
            || name.to_ascii_lowercase().ends_with(".zip.age"))
}

/// The digest of a `.sha256` sidecar (`<hex>  <name>`, as `shasum -a 256` writes it).
pub(crate) fn parse_sha256_sidecar(text: &str) -> Option<String> {
    let hex = text.split_whitespace().next()?.to_ascii_lowercase();
    (hex.len() == 64 && hex.bytes().all(|b| b.is_ascii_hexdigit())).then_some(hex)
}

/// Describes the version `relative` (`size` bytes, `sha256`) from its sidecar index or, if
/// it has none (or it cannot be read), from the `manifest.json` of its zip. Both are files of
/// this computer; `zip` may be absent when the index is enough.
pub(crate) async fn describe(
    relative: &str,
    size: u64,
    sha256: Sha256,
    sidecar: Option<&Path>,
    zip: Option<&Path>,
) -> Result<ScannedVersion, String> {
    let found = Found {
        relative: relative.to_owned(),
        path: zip.map(Path::to_path_buf).unwrap_or_default(),
        size,
    };
    if let Some(sidecar) = sidecar
        && let Some(version) = from_index(&found, sidecar, sha256.clone()).await
    {
        return Ok(version);
    }
    if zip.is_none() {
        return Err("sin índice legible y sin el zip".to_owned());
    }
    tokio::task::spawn_blocking(move || from_manifest(&found, sha256))
        .await
        .map_err(|e| format!("scan failed: {e}"))?
}

/// The SHA-256 of a file of this computer, in hexadecimal.
pub(crate) fn hash_file(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut reader = std::io::BufReader::with_capacity(256 * 1024, file);
    let mut hasher = <sha2::Sha256 as sha2::Digest>::new();
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = std::io::Read::read(&mut reader, &mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        sha2::Digest::update(&mut hasher, buf.get(..n).unwrap_or_default());
    }
    let digest = sha2::Digest::finalize(hasher);
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

fn visible_dirs(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<(String, PathBuf)> = read
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .filter(|(name, _)| !name.starts_with('.'))
        .collect();
    out.sort();
    out
}

/// Every `<server>/<plan>/<version>.zip` of the repository.
fn walk(root: &Path) -> Vec<Found> {
    let mut found = Vec::new();
    for (server, server_dir) in visible_dirs(root) {
        for (plan, plan_dir) in visible_dirs(&server_dir) {
            let Ok(read) = std::fs::read_dir(&plan_dir) else {
                continue;
            };
            let mut zips: Vec<(String, PathBuf, u64)> = read
                .filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let meta = e.metadata().ok()?;
                    (meta.is_file() && is_version_file(&name)).then(|| (name, e.path(), meta.len()))
                })
                .collect();
            zips.sort();
            for (name, path, size) in zips {
                found.push(Found {
                    relative: format!("{server}/{plan}/{name}"),
                    path,
                    size,
                });
            }
        }
    }
    found
}

fn sha256_of(path: &Path) -> Result<String, String> {
    if let Some(hex) = arka_engines::archive::read_sha256_sidecar(path) {
        return Ok(hex);
    }
    hash_file(path)
}

fn kind_of(raw: &str) -> Option<SourceKind> {
    match raw {
        "database" => Some(SourceKind::Database),
        "files" => Some(SourceKind::Files),
        _ => None,
    }
}

/// The version from its sidecar index.
async fn from_index(found: &Found, sidecar: &Path, sha256: Sha256) -> Option<ScannedVersion> {
    let mut conn = open_index(sidecar).await.ok()?;
    let meta: IndexMeta = read_index_meta(&mut conn).await.ok()?;
    let kind = kind_of(&meta.backup.kind)?;
    let contents = match kind {
        SourceKind::Database => {
            let tables: Vec<_> = meta.tables.iter().filter(|t| t.kind == "table").collect();
            ContentsSummary::Database {
                tables: u32::try_from(tables.len()).unwrap_or(u32::MAX),
                rows: tables.iter().filter_map(|t| t.rows).sum(),
                excluded_data: Vec::new(),
                server_version: meta.server.server_version.clone(),
                breakdown: Vec::new(),
            }
        }
        SourceKind::Files => {
            let counts = sqlx::query(
                "SELECT COALESCE(SUM(kind = 'file' AND status IN ('stored', 'changed')), 0), \
                 COALESCE(SUM(kind = 'dir'), 0) FROM files",
            )
            .fetch_one(&mut conn)
            .await
            .ok();
            let (files, dirs) = counts.map_or((0, 0), |r| (r.get::<i64, _>(0), r.get::<i64, _>(1)));
            ContentsSummary::Files {
                files: u64::try_from(files).unwrap_or(0),
                directories: u64::try_from(dirs).unwrap_or(0),
                breakdown: Vec::new(),
            }
        }
    };
    close_index(conn).await;
    let b = &meta.backup;
    Some(ScannedVersion {
        file: RepositoryPath::new(&found.relative).ok()?,
        stored_size: ByteSize::new(found.size),
        sha256,
        version_id: b.version_id.parse().ok(),
        run_id: b.run_id.parse().ok(),
        plan_id: meta.plan.id.parse().ok(),
        plan_name: Some(meta.plan.name.clone()).filter(|n| !n.is_empty()),
        server_id: meta.server.id.parse().ok(),
        server_name: Some(meta.server.name.clone()).filter(|n| !n.is_empty()),
        kind,
        created_at: b.created_at,
        original_size: ByteSize::new(b.original_bytes),
        contents,
        warnings: b.warnings,
        origin: ScanOrigin::Index,
        destination: None,
        sealed: None,
        dedup: None,
    })
}

/// The version from its `manifest.json`.
fn from_manifest(found: &Found, sha256: Sha256) -> Result<ScannedVersion, String> {
    let bytes = arka_engines::archive::read_entry(&found.path, "manifest.json", MAX_MANIFEST)
        .map_err(|e| format!("sin índice y sin manifest.json legible: {e}"))?;
    let manifest: Value =
        serde_json::from_slice(&bytes).map_err(|e| format!("manifest.json no válido: {e}"))?;
    if manifest["format"].as_str() != Some("arka-backup") {
        return Err("no es una versión de Arka".to_owned());
    }
    let kind = manifest["kind"]
        .as_str()
        .and_then(kind_of)
        .ok_or_else(|| "manifest.json sin tipo".to_owned())?;
    let (contents, warnings) = manifest_contents(kind, &manifest);
    let created_at = manifest["created_at"]
        .as_str()
        .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|t| t.with_timezone(&Utc));
    Ok(ScannedVersion {
        file: RepositoryPath::new(&found.relative).map_err(|e| e.to_string())?,
        stored_size: ByteSize::new(found.size),
        sha256,
        version_id: None,
        run_id: manifest["run_id"].as_str().and_then(|r| r.parse().ok()),
        plan_id: manifest["plan"]["id"].as_str().and_then(|r| r.parse().ok()),
        plan_name: manifest["plan"]["name"].as_str().map(str::to_owned),
        server_id: manifest["server"]["id"]
            .as_str()
            .and_then(|r| r.parse().ok()),
        server_name: manifest["server"]["name"].as_str().map(str::to_owned),
        kind,
        created_at,
        original_size: ByteSize::new(manifest_u64(&manifest["original_size"])),
        contents,
        warnings,
        origin: ScanOrigin::Manifest,
        destination: None,
        sealed: None,
        dedup: None,
    })
}

/// See the module docs.
#[derive(Debug, Clone)]
pub struct VolumeScanner {
    store: Arc<VolumeDestination>,
}

impl VolumeScanner {
    #[must_use]
    pub const fn new(store: Arc<VolumeDestination>) -> Self {
        Self { store }
    }
}

#[async_trait]
impl RepositoryScanner for VolumeScanner {
    async fn scan(&self) -> Result<RepositoryScan, StoreError> {
        scan_root(self.store.config().root.clone()).await
    }
}

/// Scans the repository at `root` (a folder of any volume of this computer): what
/// [`VolumeScanner`] does for *Este Mac*, reused by the other volume destinations.
pub async fn scan_root(root: PathBuf) -> Result<RepositoryScan, StoreError> {
    {
        if !root.is_dir() {
            return Err(StoreError::Unavailable(format!(
                "{} is not connected",
                root.display()
            )));
        }
        let walk_root = root.clone();
        let found = tokio::task::spawn_blocking(move || walk(&walk_root))
            .await
            .map_err(|e| StoreError::Io(format!("scan failed: {e}")))?;
        let mut scan = RepositoryScan::default();
        let catalog_file = root.join(".arka").join("catalog.json");
        let catalog = crate::storage::catalog_json::entries_by_file(
            tokio::fs::read(&catalog_file).await.ok().as_deref(),
        );
        for f in found {
            // An encrypted copy: described by the catalog of the destination.
            if let Some(clear) = f.relative.strip_suffix(".age") {
                match catalog.get(clear) {
                    Some(entry) if entry.key.is_some() => {
                        let mut version = crate::storage::catalog_json::scanned(entry);
                        if let Some(sealed) = version.sealed.as_mut() {
                            sealed.size = ByteSize::new(f.size);
                        }
                        scan.versions.push(version);
                    }
                    _ => scan.unreadable.push(UnreadableFile {
                        file: f.relative,
                        reason: SEALED_WITHOUT_CATALOG.to_owned(),
                    }),
                }
                continue;
            }
            let path = f.path.clone();
            let hashed = tokio::task::spawn_blocking(move || sha256_of(&path))
                .await
                .map_err(|e| StoreError::Io(format!("scan failed: {e}")))?;
            let sha256 = match hashed.and_then(|hex| Sha256::new(&hex).map_err(|e| e.to_string())) {
                Ok(sha) => sha,
                Err(reason) => {
                    scan.unreadable.push(UnreadableFile {
                        file: f.relative,
                        reason,
                    });
                    continue;
                }
            };
            let sidecar = f.path.with_file_name(index_sidecar_name(
                f.path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or_default(),
                false,
            ));
            let sidecar = sidecar.is_file().then_some(sidecar);
            match describe(
                &f.relative,
                f.size,
                sha256,
                sidecar.as_deref(),
                Some(&f.path),
            )
            .await
            {
                Ok(version) => scan.versions.push(version),
                Err(reason) => scan.unreadable.push(UnreadableFile {
                    file: f.relative,
                    reason,
                }),
            }
        }
        Ok(scan)
    }
}
