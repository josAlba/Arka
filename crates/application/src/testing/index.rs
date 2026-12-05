//! In-memory index of the versions: [`MemoryVersionIndex`] is both the writer (the pipeline
//! records what it would write, by staging path) and the reader (seeded by repository path,
//! or published from what was written).

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use arka_domain::catalog::RepositoryPath;
use async_trait::async_trait;

use super::lock;
use crate::ports::{
    DirScope, FileChange, FileDiff, FilePattern, INDEX_FORMAT_VERSION, IndexComparison,
    IndexDirEntry, IndexError, IndexFile, IndexFileKind, IndexMeta, IndexReport, IndexTreeStats,
    PageRequest, TableDiff, VersionIndexReader, VersionIndexSink, VersionIndexWriter,
};

/// What an index holds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IndexData {
    pub meta: IndexMeta,
    pub files: Vec<IndexFile>,
    /// `finish` was called.
    pub finished: bool,
}

#[derive(Default)]
struct State {
    written: HashMap<PathBuf, IndexData>,
    /// Size of every `add_files` batch, by staging path (issue #57: rows stream).
    batches: HashMap<PathBuf, Vec<usize>>,
    stored: BTreeMap<RepositoryPath, IndexData>,
    /// Versions whose sidecar is missing (the reader "regenerates" it from the zip).
    without_sidecar: Vec<RepositoryPath>,
    fail_create: Option<IndexError>,
}

/// See the module docs.
#[derive(Clone, Default)]
pub struct MemoryVersionIndex {
    state: Arc<Mutex<State>>,
}

impl MemoryVersionIndex {
    /// The index written at `path` of the staging area.
    #[must_use]
    pub fn written(&self, path: &Path) -> Option<IndexData> {
        lock(&self.state).written.get(path).cloned()
    }

    /// Every index written, by staging path.
    #[must_use]
    pub fn all_written(&self) -> Vec<(PathBuf, IndexData)> {
        lock(&self.state)
            .written
            .iter()
            .map(|(p, d)| (p.clone(), d.clone()))
            .collect()
    }

    /// Sizes of the `add_files` batches of every index written, by staging path.
    #[must_use]
    pub fn write_batches(&self) -> Vec<(PathBuf, Vec<usize>)> {
        lock(&self.state)
            .batches
            .iter()
            .map(|(p, b)| (p.clone(), b.clone()))
            .collect()
    }

    /// Makes `data` the index of the stored version `version`.
    pub fn insert(&self, version: &RepositoryPath, data: IndexData) {
        lock(&self.state).stored.insert(version.clone(), data);
    }

    /// Only the zip has the index: `search` does not see it.
    pub fn drop_sidecar(&self, version: &RepositoryPath) {
        lock(&self.state).without_sidecar.push(version.clone());
    }

    pub fn fail_create(&self, error: IndexError) {
        lock(&self.state).fail_create = Some(error);
    }

    fn get(&self, version: &RepositoryPath) -> Option<IndexData> {
        lock(&self.state).stored.get(version).cloned()
    }
}

struct MemorySink {
    path: PathBuf,
    state: Arc<Mutex<State>>,
}

#[async_trait]
impl VersionIndexWriter for MemoryVersionIndex {
    async fn create(&self, path: &Path) -> Result<Box<dyn VersionIndexSink>, IndexError> {
        let mut state = lock(&self.state);
        if let Some(e) = state.fail_create.clone() {
            return Err(e);
        }
        state.written.insert(path.to_owned(), IndexData::default());
        Ok(Box::new(MemorySink {
            path: path.to_owned(),
            state: self.state.clone(),
        }))
    }

    async fn open(
        &self,
        path: &Path,
    ) -> Result<Box<dyn futures::io::AsyncRead + Unpin + Send>, IndexError> {
        let state = lock(&self.state);
        let data = state
            .written
            .get(path)
            .ok_or_else(|| IndexError::Io(format!("{} not found", path.display())))?;
        let bytes = format!("arka-index:{}", data.files.len()).into_bytes();
        Ok(Box::new(futures::io::Cursor::new(bytes)))
    }
}

#[async_trait]
impl VersionIndexSink for MemorySink {
    async fn add_files(&mut self, files: Vec<IndexFile>) -> Result<(), IndexError> {
        let mut state = lock(&self.state);
        state
            .batches
            .entry(self.path.clone())
            .or_default()
            .push(files.len());
        if let Some(data) = state.written.get_mut(&self.path) {
            data.files.extend(files);
        }
        Ok(())
    }

    async fn set_stored_sizes(&mut self, sizes: &[(String, u64)]) -> Result<(), IndexError> {
        if let Some(data) = lock(&self.state).written.get_mut(&self.path) {
            for (name, size) in sizes {
                for row in &mut data.files {
                    if row.zip_entry.as_deref() == Some(name.as_str()) {
                        row.stored_size = Some(*size);
                    }
                }
            }
        }
        Ok(())
    }

    async fn finish(self: Box<Self>, meta: IndexMeta) -> Result<u64, IndexError> {
        let mut state = lock(&self.state);
        let data = state.written.entry(self.path.clone()).or_default();
        data.meta = meta;
        data.finished = true;
        Ok(150 * data.files.len() as u64 + 4096)
    }
}

/// `*` and `?` within a segment, `**` across segments (enough for the fakes).
fn glob_match(pattern: &[u8], text: &[u8]) -> bool {
    match (pattern.first(), text.first()) {
        (None, None) => true,
        (Some(b'*'), _) if pattern.get(1) == Some(&b'*') => {
            let rest = pattern.get(2..).unwrap_or_default();
            let rest = rest.strip_prefix(b"/").unwrap_or(rest);
            (0..=text.len()).any(|i| glob_match(rest, text.get(i..).unwrap_or_default()))
        }
        (Some(b'*'), _) => {
            let rest = pattern.get(1..).unwrap_or_default();
            let mut i = 0;
            loop {
                if glob_match(rest, text.get(i..).unwrap_or_default()) {
                    return true;
                }
                match text.get(i) {
                    Some(b'/') | None => return false,
                    Some(_) => i += 1,
                }
            }
        }
        (Some(b'?'), Some(c)) if *c != b'/' => glob_match(
            pattern.get(1..).unwrap_or_default(),
            text.get(1..).unwrap_or_default(),
        ),
        (Some(p), Some(c)) if p == c => glob_match(
            pattern.get(1..).unwrap_or_default(),
            text.get(1..).unwrap_or_default(),
        ),
        _ => false,
    }
}

/// The search semantics of the adapters.
#[must_use]
pub fn pattern_matches(pattern: &FilePattern, path: &str) -> bool {
    match pattern {
        FilePattern::Contains(text) => path.to_lowercase().contains(&text.to_lowercase()),
        FilePattern::Glob(glob) => {
            let glob = glob.trim_start_matches('/');
            if glob.contains('/') {
                glob_match(glob.as_bytes(), path.as_bytes())
            } else {
                let name = path.rsplit('/').next().unwrap_or(path);
                glob_match(glob.as_bytes(), name.as_bytes())
            }
        }
    }
}

fn list(files: &[IndexFile], dir: &str, scope: DirScope) -> Vec<IndexDirEntry> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let mut out: BTreeMap<String, IndexDirEntry> = BTreeMap::new();
    for f in files {
        if scope == DirScope::InZip && !f.status.is_in_zip() && f.kind != IndexFileKind::Dir {
            continue;
        }
        let Some(rest) = f.path.strip_prefix(&prefix) else {
            continue;
        };
        if rest.is_empty() {
            continue;
        }
        let (name, below) = match rest.split_once('/') {
            Some((name, _)) => (name.to_owned(), true),
            None => (rest.to_owned(), false),
        };
        let entry = out.entry(name.clone()).or_insert_with(|| IndexDirEntry {
            path: format!("{prefix}{name}"),
            name,
            is_dir: below,
            size: 0,
            files: 0,
            file: None,
        });
        if below {
            entry.is_dir = true;
        } else {
            entry.is_dir |= f.kind == IndexFileKind::Dir;
            entry.file = Some(f.clone());
        }
        if f.kind == IndexFileKind::File && f.status.is_in_zip() {
            entry.size += f.size;
            entry.files += 1;
        }
    }
    let mut entries: Vec<IndexDirEntry> = out.into_values().collect();
    entries.sort_by(|a, b| (!a.is_dir, &a.name).cmp(&(!b.is_dir, &b.name)));
    entries
}

#[async_trait]
impl VersionIndexReader for MemoryVersionIndex {
    async fn has_index(&self, version: &RepositoryPath) -> Result<bool, IndexError> {
        Ok(self.get(version).is_some())
    }

    async fn report(&self, version: &RepositoryPath) -> Result<Option<IndexReport>, IndexError> {
        Ok(self.get(version).map(|data| {
            let in_zip = || {
                data.files
                    .iter()
                    .filter(|f| f.kind == IndexFileKind::File && f.status.is_in_zip())
            };
            let mut largest: Vec<IndexFile> = in_zip().cloned().collect();
            largest.sort_by_key(|f| std::cmp::Reverse(f.size));
            largest.truncate(10);
            IndexReport {
                format_version: INDEX_FORMAT_VERSION,
                meta: data.meta.clone(),
                tree: IndexTreeStats {
                    files: in_zip().count() as u64,
                    directories: data
                        .files
                        .iter()
                        .filter(|f| f.kind == IndexFileKind::Dir)
                        .count() as u64,
                    symlinks: data
                        .files
                        .iter()
                        .filter(|f| f.kind == IndexFileKind::Symlink)
                        .count() as u64,
                    bytes: in_zip().map(|f| f.size).sum(),
                    largest,
                    ..IndexTreeStats::default()
                },
            }
        }))
    }

    async fn list_dir(
        &self,
        version: &RepositoryPath,
        dir: &str,
        scope: DirScope,
    ) -> Result<Option<Vec<IndexDirEntry>>, IndexError> {
        Ok(self
            .get(version)
            .map(|data| list(&data.files, dir.trim_matches('/'), scope)))
    }

    async fn search(
        &self,
        version: &RepositoryPath,
        pattern: &FilePattern,
        limit: u32,
    ) -> Result<Option<Vec<IndexFile>>, IndexError> {
        if lock(&self.state).without_sidecar.contains(version) {
            return Ok(None);
        }
        Ok(self.get(version).map(|data| {
            let mut found: Vec<IndexFile> = data
                .files
                .into_iter()
                .filter(|f| f.kind == IndexFileKind::File && pattern_matches(pattern, &f.path))
                .collect();
            found.sort_by(|a, b| a.path.cmp(&b.path));
            found.truncate(limit as usize);
            found
        }))
    }

    async fn compare(
        &self,
        a: &RepositoryPath,
        b: &RepositoryPath,
        change: Option<FileChange>,
        page: PageRequest,
    ) -> Result<Option<IndexComparison>, IndexError> {
        let (Some(a), Some(b)) = (self.get(a), self.get(b)) else {
            return Ok(None);
        };
        let files = |d: &IndexData| -> BTreeMap<String, IndexFile> {
            d.files
                .iter()
                .filter(|f| f.kind == IndexFileKind::File && f.status.is_in_zip())
                .map(|f| (f.path.clone(), f.clone()))
                .collect()
        };
        let (fa, fb) = (files(&a), files(&b));
        let mut out = IndexComparison::default();
        let mut diffs = Vec::new();
        let paths: std::collections::BTreeSet<&String> = fa.keys().chain(fb.keys()).collect();
        for path in paths {
            let (x, y) = (fa.get(path), fb.get(path));
            let kind = match (x, y) {
                (None, Some(y)) => {
                    out.added += 1;
                    out.added_bytes += y.size;
                    FileChange::Added
                }
                (Some(x), None) => {
                    out.removed += 1;
                    out.removed_bytes += x.size;
                    FileChange::Removed
                }
                (Some(x), Some(y)) if x.sha256 != y.sha256 || x.size != y.size => {
                    out.modified += 1;
                    FileChange::Modified
                }
                _ => {
                    out.unchanged += 1;
                    continue;
                }
            };
            if change.is_none_or(|c| c == kind) {
                diffs.push(FileDiff {
                    path: path.clone(),
                    change: kind,
                    size_a: x.map(|f| f.size),
                    size_b: y.map(|f| f.size),
                    sha256_a: x.and_then(|f| f.sha256.clone()),
                    sha256_b: y.and_then(|f| f.sha256.clone()),
                    mtime_a: x.and_then(|f| f.mtime),
                    mtime_b: y.and_then(|f| f.mtime),
                });
            }
        }
        out.total = diffs.len() as u64;
        out.files = diffs
            .into_iter()
            .skip(usize::try_from(page.offset()).unwrap_or(usize::MAX))
            .take(page.page_size as usize)
            .collect();
        let mut names: Vec<String> = a
            .meta
            .tables
            .iter()
            .chain(&b.meta.tables)
            .map(|t| t.name.clone())
            .collect();
        names.sort();
        names.dedup();
        for name in names {
            let ta = a.meta.tables.iter().find(|t| t.name == name);
            let tb = b.meta.tables.iter().find(|t| t.name == name);
            let change = match (ta, tb) {
                (None, Some(_)) => Some(FileChange::Added),
                (Some(_), None) => Some(FileChange::Removed),
                (Some(x), Some(y)) if x.rows != y.rows || x.dump_sha256 != y.dump_sha256 => {
                    Some(FileChange::Modified)
                }
                _ => None,
            };
            out.tables.push(TableDiff {
                name,
                change,
                rows_a: ta.and_then(|t| t.rows),
                rows_b: tb.and_then(|t| t.rows),
                dump_sha256_a: ta.and_then(|t| t.dump_sha256.clone()),
                dump_sha256_b: tb.and_then(|t| t.dump_sha256.clone()),
            });
        }
        Ok(Some(out))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glob_semantics() {
        let g = |p: &str, t: &str| pattern_matches(&FilePattern::Glob(p.into()), t);
        assert!(g("config.php", "web/config.php"));
        assert!(g("*.php", "a/b/c.php"));
        assert!(g("**/config.php", "a/b/config.php"));
        assert!(g("src/*.js", "src/a.js"));
        assert!(!g("src/*.js", "src/x/a.js"));
        assert!(pattern_matches(
            &FilePattern::Contains("CONFIG".into()),
            "web/config.php"
        ));
    }
}
