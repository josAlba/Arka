//! What the user dropped from the Finder / Explorer, and the SHA-256 of the editor.

use std::path::{Path, PathBuf};

use arka_application::files::ports::{ContentHasher, LocalFileInspector, LocalItem};
use arka_application::ports::{ConnectorError, ConnectorErrorKind};
use async_trait::async_trait;
use sha2::{Digest, Sha256};

use crate::connectors::map_io_error;

/// SHA-256 (lowercase hex).
#[derive(Debug, Clone, Copy, Default)]
pub struct Sha256Hasher;

impl ContentHasher for Sha256Hasher {
    fn sha256(&self, bytes: &[u8]) -> String {
        crate::connectors::hex_digest(&Sha256::digest(bytes))
    }
}

/// One entry of a local tree: relative path (`/`-separated), folder or file, size and date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalEntry {
    pub relative: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<chrono::DateTime<chrono::Utc>>,
}

/// Every folder and file under `root` (depth first, folders before their content). Symbolic
/// links are skipped, never followed; names that are not UTF-8 too.
pub(crate) async fn walk(root: &Path) -> Result<Vec<LocalEntry>, ConnectorError> {
    let mut out = Vec::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let mut read = tokio::fs::read_dir(&dir)
            .await
            .map_err(|e| map_io_error(&e, &dir.display().to_string()))?;
        let mut children = Vec::new();
        while let Some(entry) = read
            .next_entry()
            .await
            .map_err(|e| map_io_error(&e, &dir.display().to_string()))?
        {
            children.push(entry);
        }
        children.sort_by_key(tokio::fs::DirEntry::file_name);
        for entry in children {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                tracing::debug!(dir = %dir.display(), "skipping a non UTF-8 name");
                continue;
            };
            let path = entry.path();
            let md = tokio::fs::symlink_metadata(&path)
                .await
                .map_err(|e| map_io_error(&e, &path.display().to_string()))?;
            if md.file_type().is_symlink() {
                continue;
            }
            let relative = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let modified = md
                .modified()
                .ok()
                .map(chrono::DateTime::<chrono::Utc>::from);
            if md.is_dir() {
                out.push(LocalEntry {
                    relative: relative.clone(),
                    path: path.clone(),
                    is_dir: true,
                    size: 0,
                    modified,
                });
                stack.push((path, relative));
            } else if md.is_file() {
                out.push(LocalEntry {
                    relative,
                    path,
                    is_dir: false,
                    size: md.len(),
                    modified,
                });
            }
        }
    }
    // Folders before what they contain.
    out.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(out)
}

/// Inspects dropped items over `tokio::fs`.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalTreeInspector;

#[async_trait]
impl LocalFileInspector for LocalTreeInspector {
    async fn inspect(&self, path: &Path) -> Result<LocalItem, ConnectorError> {
        let md = tokio::fs::symlink_metadata(path)
            .await
            .map_err(|e| map_io_error(&e, &path.display().to_string()))?;
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .map(str::to_owned)
            .ok_or_else(|| {
                ConnectorError::new(
                    ConnectorErrorKind::InvalidInput,
                    format!("{} has no usable name", path.display()),
                )
            })?;
        if md.is_dir() {
            let entries = walk(path).await?;
            let files = entries.iter().filter(|e| !e.is_dir).count() as u64;
            Ok(LocalItem {
                path: path.to_path_buf(),
                name,
                is_dir: true,
                size: entries.iter().map(|e| e.size).sum(),
                files,
            })
        } else if md.is_file() {
            Ok(LocalItem {
                path: path.to_path_buf(),
                name,
                is_dir: false,
                size: md.len(),
                files: 1,
            })
        } else {
            Err(ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                format!("{} is not a file nor a folder", path.display()),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    #[tokio::test]
    async fn walks_folders_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("fotos/2026")).unwrap();
        std::fs::write(dir.path().join("fotos/a.jpg"), b"aaaa").unwrap();
        std::fs::write(dir.path().join("fotos/2026/b.jpg"), b"bb").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink("/etc", dir.path().join("fotos/link")).unwrap();
        let item = LocalTreeInspector
            .inspect(&dir.path().join("fotos"))
            .await
            .unwrap();
        assert_eq!(
            (item.name.as_str(), item.is_dir, item.size, item.files),
            ("fotos", true, 6, 2)
        );
        let entries = walk(&dir.path().join("fotos")).await.unwrap();
        let names: Vec<_> = entries.iter().map(|e| e.relative.as_str()).collect();
        assert_eq!(names, vec!["2026", "2026/b.jpg", "a.jpg"]);
        assert!(
            LocalTreeInspector
                .inspect(&dir.path().join("nope"))
                .await
                .is_err()
        );
        assert_eq!(
            Sha256Hasher.sha256(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
