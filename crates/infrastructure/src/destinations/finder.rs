//! [`RepositoryFinder`] (SDD §16.2, "Recuperar desde mis copias"): the repositories of Arka
//! (`.arka-repository.json`) on a mounted volume, at its root and two levels below. Hidden
//! folders are skipped and each folder is read once; the system volume is not walked (*Este
//! Mac* is a destination already).

use std::path::{Path, PathBuf};

use arka_application::storage::ports::{FoundRepository, RepositoryFinder};
use async_trait::async_trait;

use crate::repository::fs_ops::MARKER_FILE;

/// Folders below the mount point that are looked into.
const DEPTH: usize = 2;
/// Entries of a folder looked at (a volume full of photos is not walked entirely).
const MAX_ENTRIES: usize = 500;

fn describe(mount: &Path, dir: &Path) -> Option<FoundRepository> {
    if !dir.join(MARKER_FILE).is_file() {
        return None;
    }
    let meta = dir.join(".arka");
    let root = dir
        .strip_prefix(mount)
        .ok()?
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    Some(FoundRepository {
        root,
        encrypted: meta.join("keys").join("identity.age").is_file(),
        has_config: meta.join("config").join("arka-config.xml").is_file()
            || meta.join("config").join("arka-config.xml.age").is_file(),
    })
}

/// Blocking walk.
fn find(mount: &Path) -> Vec<FoundRepository> {
    let mut out = Vec::new();
    let mut level: Vec<PathBuf> = vec![mount.to_path_buf()];
    for depth in 0..=DEPTH {
        let mut next = Vec::new();
        for dir in &level {
            if let Some(found) = describe(mount, dir) {
                out.push(found);
                continue; // A repository holds no other repository.
            }
            if depth == DEPTH {
                continue;
            }
            let Ok(read) = std::fs::read_dir(dir) else {
                continue;
            };
            for entry in read.filter_map(Result::ok).take(MAX_ENTRIES) {
                let name = entry.file_name();
                if name.to_string_lossy().starts_with('.') {
                    continue;
                }
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    next.push(entry.path());
                }
            }
        }
        next.sort();
        level = next;
    }
    out
}

/// See the module docs.
#[derive(Debug, Clone, Copy, Default)]
pub struct FsRepositoryFinder;

#[async_trait]
impl RepositoryFinder for FsRepositoryFinder {
    async fn find(&self, mount_point: &Path) -> Vec<FoundRepository> {
        if mount_point == Path::new("/") {
            return Vec::new();
        }
        let mount = mount_point.to_path_buf();
        tokio::task::spawn_blocking(move || find(&mount))
            .await
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finds_repositories_two_levels_down() {
        let dir = tempfile::tempdir().unwrap();
        let mount = dir.path().join("KINGSTON");
        let repo = mount.join("Copias").join("Arka");
        std::fs::create_dir_all(repo.join(".arka/keys")).unwrap();
        std::fs::write(repo.join(MARKER_FILE), "{}").unwrap();
        std::fs::write(repo.join(".arka/keys/identity.age"), "x").unwrap();
        let deep = mount.join("a/b/c");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join(MARKER_FILE), "{}").unwrap();
        let found = FsRepositoryFinder.find(&mount).await;
        assert_eq!(
            found,
            vec![FoundRepository {
                root: "Copias/Arka".into(),
                encrypted: true,
                has_config: false
            }]
        );
        assert!(FsRepositoryFinder.find(Path::new("/")).await.is_empty());
    }
}
