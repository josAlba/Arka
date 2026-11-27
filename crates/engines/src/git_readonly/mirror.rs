//! The incremental cache of a `.git` folder downloaded from a server: what to download,
//! what to keep and what to delete, from the remote listing and the last manifest.
//!
//! Objects (`objects/xx/…`, packs and their indexes) are content-addressed: once downloaded
//! they never change. Refs, `HEAD`, `config`, `packed-refs` and `index` are compared by size
//! and date. Hooks, LFS objects, submodules, locks and alternates are never downloaded.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::common::{EngineError, Result};

/// Name of the manifest inside the cache folder (next to `.git`).
pub const MANIFEST: &str = ".arka-mirror.json";

/// The most a read-only mirror may download (packs included).
pub const MAX_MIRROR_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// A file of the remote `.git` folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteFile {
    /// Relative to `.git`, with `/`.
    pub rel: String,
    pub size: u64,
    /// Seconds since the Unix epoch, when the server reports it.
    pub mtime: Option<i64>,
}

/// What was downloaded last time.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Manifest {
    pub files: BTreeMap<String, (u64, Option<i64>)>,
}

impl Manifest {
    /// The manifest of `cache` (empty when missing or unreadable: everything is fetched
    /// again).
    pub async fn load(cache: &Path) -> Self {
        match tokio::fs::read(cache.join(MANIFEST)).await {
            Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    pub async fn save(&self, cache: &Path) -> Result<()> {
        let json = serde_json::to_vec(self)
            .map_err(|e| EngineError::Internal(format!("mirror manifest: {e}")))?;
        let tmp = cache.join(format!("{MANIFEST}.partial"));
        tokio::fs::write(&tmp, json)
            .await
            .map_err(|e| EngineError::from_io(&e, "mirror manifest"))?;
        tokio::fs::rename(&tmp, cache.join(MANIFEST))
            .await
            .map_err(|e| EngineError::from_io(&e, "mirror manifest"))
    }
}

/// Whether a file of `.git` is needed to read refs, commits and the index.
#[must_use]
pub fn wanted(rel: &str) -> bool {
    let rel = rel.trim_start_matches('/');
    if rel.is_empty()
        || rel.split('/').any(|s| s == ".." || s.is_empty())
        || rel.ends_with(".lock")
        || rel.ends_with(".keep")
    {
        return false;
    }
    let first = rel.split('/').next().unwrap_or_default();
    match first {
        "hooks" | "lfs" | "modules" | "worktrees" | "info" | "rr-cache" | "logs" => false,
        "objects" => !rel.starts_with("objects/info/"),
        _ => true,
    }
}

/// Content-addressed files never change once written.
#[must_use]
pub fn is_immutable(rel: &str) -> bool {
    let Some(rest) = rel.strip_prefix("objects/") else {
        return false;
    };
    rest.starts_with("pack/pack-")
        || rest.len() > 3
            && rest.as_bytes().get(2) == Some(&b'/')
            && rest.bytes().take(2).all(|b| b.is_ascii_hexdigit())
}

/// The work of one synchronisation.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MirrorPlan {
    pub download: Vec<RemoteFile>,
    /// Local files no longer on the server (a repacked object, a deleted ref).
    pub delete: Vec<String>,
    /// Bytes to download.
    pub bytes: u64,
    /// Bytes of the whole mirror after the synchronisation.
    pub total: u64,
}

/// What to download and delete so that the cache matches `remote`.
pub fn plan(remote: &[RemoteFile], local: &Manifest) -> Result<MirrorPlan> {
    let mut out = MirrorPlan::default();
    let mut seen = std::collections::BTreeSet::new();
    for file in remote.iter().filter(|f| wanted(&f.rel)) {
        seen.insert(file.rel.as_str());
        out.total = out.total.saturating_add(file.size);
        let unchanged = local.files.get(&file.rel).is_some_and(|(size, mtime)| {
            *size == file.size && (is_immutable(&file.rel) || *mtime == file.mtime)
        });
        if !unchanged {
            out.bytes = out.bytes.saturating_add(file.size);
            out.download.push(file.clone());
        }
    }
    if out.total > MAX_MIRROR_BYTES {
        return Err(EngineError::InvalidInput(format!(
            "the .git folder has {} MB; the read-only mode reads at most {} MB",
            out.total / 1_048_576,
            MAX_MIRROR_BYTES / 1_048_576
        )));
    }
    out.delete = local
        .files
        .keys()
        .filter(|k| !seen.contains(k.as_str()))
        .cloned()
        .collect();
    // Refs and `HEAD` last: objects first, so a half-done download never points to an object
    // that is not there yet.
    out.download
        .sort_by_key(|f| (!f.rel.starts_with("objects/"), f.rel.clone()));
    Ok(out)
}

/// The local path of a file of the mirror (`<cache>/.git/<rel>`), refusing anything that
/// would leave the folder.
pub fn local_path(cache: &Path, rel: &str) -> Result<PathBuf> {
    if !wanted(rel) || rel.contains('\\') || rel.contains(':') {
        return Err(EngineError::InvalidInput(format!(
            "mirror: unexpected path {rel:?}"
        )));
    }
    Ok(rel
        .split('/')
        .fold(cache.join(".git"), |p, segment| p.join(segment)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(rel: &str, size: u64, mtime: i64) -> RemoteFile {
        RemoteFile {
            rel: rel.to_owned(),
            size,
            mtime: Some(mtime),
        }
    }

    #[test]
    fn only_what_is_read_is_wanted() {
        for ok in [
            "HEAD",
            "config",
            "packed-refs",
            "index",
            "refs/heads/main",
            "objects/ab/cdef",
            "objects/pack/pack-1.pack",
        ] {
            assert!(wanted(ok), "{ok}");
        }
        for no in [
            "hooks/pre-commit",
            "lfs/objects/x",
            "modules/sub/HEAD",
            "index.lock",
            "objects/info/alternates",
            "objects/pack/pack-1.keep",
            "../etc/passwd",
            "refs//x",
            "logs/HEAD",
        ] {
            assert!(!wanted(no), "{no}");
        }
        assert!(is_immutable("objects/ab/cdef"));
        assert!(is_immutable("objects/pack/pack-1.idx"));
        assert!(!is_immutable("refs/heads/main"));
        assert!(!is_immutable("objects/info/packs"));
    }

    #[test]
    fn plans_are_incremental() {
        let remote = vec![
            f("HEAD", 21, 10),
            f("refs/heads/main", 41, 20),
            f("objects/pack/pack-1.pack", 1000, 5),
            f("hooks/post-update", 10, 1),
        ];
        let first = plan(&remote, &Manifest::default()).unwrap();
        assert_eq!(first.download.len(), 3);
        assert_eq!(first.bytes, 1062);
        assert_eq!(
            first.download[0].rel, "objects/pack/pack-1.pack",
            "objects first"
        );
        let mut manifest = Manifest::default();
        for file in &first.download {
            manifest
                .files
                .insert(file.rel.clone(), (file.size, file.mtime));
        }
        manifest.files.insert("objects/ab/gone".into(), (5, None));
        // The ref moved; the pack got a new date but is immutable.
        let later = vec![
            f("HEAD", 21, 10),
            f("refs/heads/main", 41, 30),
            f("objects/pack/pack-1.pack", 1000, 99),
        ];
        let next = plan(&later, &manifest).unwrap();
        assert_eq!(next.download.len(), 1);
        assert_eq!(next.download[0].rel, "refs/heads/main");
        assert_eq!(next.delete, ["objects/ab/gone"]);
    }

    #[test]
    fn huge_mirrors_and_escaping_paths_are_refused() {
        let big = vec![f("objects/pack/pack-1.pack", MAX_MIRROR_BYTES + 1, 0)];
        assert!(plan(&big, &Manifest::default()).is_err());
        let cache = Path::new("/tmp/cache");
        assert_eq!(
            local_path(cache, "refs/heads/main").unwrap(),
            Path::new("/tmp/cache/.git/refs/heads/main")
        );
        assert!(local_path(cache, "../x").is_err());
        assert!(local_path(cache, "refs\\x").is_err());
    }

    #[tokio::test]
    async fn manifests_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let mut manifest = Manifest::default();
        manifest.files.insert("HEAD".into(), (21, Some(3)));
        manifest.save(dir.path()).await.unwrap();
        assert_eq!(Manifest::load(dir.path()).await, manifest);
        assert_eq!(
            Manifest::load(&dir.path().join("none")).await,
            Manifest::default()
        );
    }
}
