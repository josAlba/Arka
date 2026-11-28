//! ReadOnly mode (SDD §6.14): a server that cannot run `git` (FTP, or SSH without exec).
//! Only the metadata of `.git` is downloaded, with an incremental cache per repository
//! (`<cache>/<server>/<hash of the path>/.git`), and read here with `gix`. The changes of the
//! working tree are *probable*: the index against the remote listing.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_application::dto::EntryKind;
use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, ConnectorRegistry, FileFilter, FileSource, ResolvedAccess,
    TransferContext,
};
use arka_application::source_control::dto::{
    GitCommitDetailDto, GitGraphDto, GitModeDto, GitStatusDto,
};
use arka_application::source_control::ports::{GitReader, GraphPage};
use arka_domain::source_control::{CommitId, work_tree_of};
use arka_domain::tasks::{Glob, RemotePath};
use arka_engines::git_readonly::{self, Manifest, RemoteFile, WorktreeFile};
use async_trait::async_trait;
use futures::StreamExt;
use sha2::{Digest, Sha256};

use super::convert;
use crate::connectors::compat::FuturesRead;
use crate::connectors::{map_engine_error, map_io_error};

/// A mirror refreshed this recently is not listed again (the view asks for status and graph
/// one after the other).
const FRESH_FOR: Duration = Duration::from_secs(5);
/// Files of the working tree compared with the index.
const MAX_WORKTREE_ENTRIES: usize = 100_000;
/// Bounds a detection walk.
const DETECT_TIMEOUT: Duration = Duration::from_secs(20);

fn glob(pattern: &str) -> Result<Glob, ConnectorError> {
    Glob::new(pattern).map_err(|e| ConnectorError::new(ConnectorErrorKind::Internal, e.to_string()))
}

fn filter(include: &[&str], exclude: &[&str]) -> Result<FileFilter, ConnectorError> {
    Ok(FileFilter {
        include: include.iter().map(|p| glob(p)).collect::<Result<_, _>>()?,
        exclude: exclude.iter().map(|p| glob(p)).collect::<Result<_, _>>()?,
        follow_symlinks: false,
        // The mirror of a `.git` folder: every file, whatever the ignore files say.
        ignore: arka_domain::tasks::FileSelectionOptions::none(),
    })
}

fn join(root: &RemotePath, rel: &str) -> Result<RemotePath, ConnectorError> {
    RemotePath::new(format!("{}/{rel}", root.as_str().trim_end_matches('/')))
        .map_err(|e| ConnectorError::new(ConnectorErrorKind::InvalidInput, e.to_string()))
}

async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> arka_engines::Result<T> + Send + 'static,
) -> Result<T, ConnectorError> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| ConnectorError::new(ConnectorErrorKind::Internal, e.to_string()))?
        .map_err(map_engine_error)
}

#[derive(Default)]
struct MirrorState {
    lock: tokio::sync::Mutex<Option<Instant>>,
}

/// `GitReader` over the files of `.git`.
pub struct ReadOnlyGitReader {
    connectors: Arc<ConnectorRegistry>,
    cache_root: PathBuf,
    mirrors: Mutex<HashMap<PathBuf, Arc<MirrorState>>>,
}

impl std::fmt::Debug for ReadOnlyGitReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReadOnlyGitReader")
            .field("cache_root", &self.cache_root)
            .finish_non_exhaustive()
    }
}

impl ReadOnlyGitReader {
    #[must_use]
    pub fn new(connectors: Arc<ConnectorRegistry>, cache_root: impl Into<PathBuf>) -> Self {
        Self {
            connectors,
            cache_root: cache_root.into(),
            mirrors: Mutex::new(HashMap::new()),
        }
    }

    fn source(&self, conn: &ResolvedAccess) -> Result<Arc<dyn FileSource>, ConnectorError> {
        self.connectors.file_source(conn.kind())
    }

    /// `<cache>/<server>/<16 hex of sha256(path)>`.
    #[must_use]
    pub fn cache_dir(&self, conn: &ResolvedAccess, repo: &RemotePath) -> PathBuf {
        let digest = Sha256::digest(repo.as_str().as_bytes());
        let hex: String = digest.iter().take(8).map(|b| format!("{b:02x}")).collect();
        self.cache_root.join(conn.server_id.to_string()).join(hex)
    }

    /// Brings the mirror of `repo` up to date and returns its `.git` folder.
    pub async fn mirror(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        ctx: &TransferContext,
    ) -> Result<PathBuf, ConnectorError> {
        let cache = self.cache_dir(conn, repo);
        let state = self
            .mirrors
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(cache.clone())
            .or_default()
            .clone();
        let mut synced = state.lock.lock().await;
        if synced.is_some_and(|at| at.elapsed() < FRESH_FOR) {
            return Ok(cache.join(".git"));
        }
        let source = self.source(conn)?;
        let git = join(repo, ".git")?;
        let listing = source
            .list(
                conn,
                &git,
                &filter(
                    &[],
                    &[
                        "hooks",
                        "lfs",
                        "modules",
                        "logs",
                        "info",
                        "worktrees",
                        "rr-cache",
                    ],
                )?,
                &ctx.cancel,
            )
            .await?
            .entries;
        let mut remote = Vec::new();
        futures::pin_mut!(listing);
        while let Some(entry) = listing.next().await {
            let entry = match entry {
                Ok(e) => e,
                // An unreadable file of `.git` (a lock that vanished): skip it.
                Err(e)
                    if matches!(
                        e.kind,
                        ConnectorErrorKind::NotFound | ConnectorErrorKind::PermissionDenied
                    ) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            };
            if entry.kind == EntryKind::File {
                remote.push(RemoteFile {
                    rel: entry.relative.replace('\\', "/"),
                    size: entry.size,
                    mtime: entry.modified.map(|m| m.timestamp()),
                });
            }
        }
        if !remote.iter().any(|f| f.rel == "HEAD") {
            return Err(ConnectorError::new(
                ConnectorErrorKind::NotFound,
                format!("{repo}: not a git repository"),
            ));
        }
        let mut manifest = Manifest::load(&cache).await;
        let plan = git_readonly::plan(&remote, &manifest).map_err(map_engine_error)?;
        tracing::debug!(%repo, files = plan.download.len(), bytes = plan.bytes, "read-only git mirror");
        for rel in &plan.delete {
            if let Ok(path) = git_readonly::local_path(&cache, rel) {
                let _ = tokio::fs::remove_file(&path).await;
            }
            manifest.files.remove(rel);
        }
        for file in &plan.download {
            ctx.check()?;
            let local = git_readonly::local_path(&cache, &file.rel).map_err(map_engine_error)?;
            download(&*source, conn, &join(&git, &file.rel)?, &local).await?;
            manifest
                .files
                .insert(file.rel.clone(), (file.size, file.mtime));
            // Saved as it goes: an interrupted sync resumes where it stopped.
            if file.rel.starts_with("objects/") {
                manifest.save(&cache).await.map_err(map_engine_error)?;
            }
        }
        manifest.save(&cache).await.map_err(map_engine_error)?;
        *synced = Some(Instant::now());
        Ok(cache.join(".git"))
    }

    /// The files of the working tree (without `.git`), and whether the listing was cut.
    async fn worktree(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        ctx: &TransferContext,
    ) -> Result<(Vec<WorktreeFile>, bool), ConnectorError> {
        let listing = self
            .source(conn)?
            .list(conn, repo, &filter(&[], &[".git"])?, &ctx.cancel)
            .await?
            .entries;
        futures::pin_mut!(listing);
        let mut files = Vec::new();
        while let Some(entry) = listing.next().await {
            let Ok(entry) = entry else { continue };
            if entry.kind != EntryKind::Directory {
                if files.len() == MAX_WORKTREE_ENTRIES {
                    return Ok((files, true));
                }
                files.push((
                    entry.relative.replace('\\', "/"),
                    entry.size,
                    entry.modified.map(|m| m.timestamp()),
                ));
            }
        }
        Ok((files, false))
    }
}

/// One file of `.git` to its place in the mirror (temporary name, then rename).
async fn download(
    source: &dyn FileSource,
    conn: &ResolvedAccess,
    remote: &RemotePath,
    local: &Path,
) -> Result<(), ConnectorError> {
    if let Some(dir) = local.parent() {
        tokio::fs::create_dir_all(dir)
            .await
            .map_err(|e| map_io_error(&e, &dir.display().to_string()))?;
    }
    let tmp = local.with_extension("arka-partial");
    let reader = source.open(conn, remote.as_str()).await?;
    let mut file = tokio::fs::File::create(&tmp)
        .await
        .map_err(|e| map_io_error(&e, &tmp.display().to_string()))?;
    let copied = tokio::io::copy(&mut FuturesRead(reader), &mut file).await;
    drop(file);
    if let Err(e) = copied {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(map_io_error(&e, remote.as_str()));
    }
    tokio::fs::rename(&tmp, local)
        .await
        .map_err(|e| map_io_error(&e, &local.display().to_string()))
}

#[async_trait]
impl GitReader for ReadOnlyGitReader {
    async fn detect(
        &self,
        conn: &ResolvedAccess,
        roots: &[RemotePath],
        depth: u8,
        ctx: &TransferContext,
    ) -> Result<Vec<RemotePath>, ConnectorError> {
        let source = self.source(conn)?;
        // `.git` at most `depth + 1` segments down; nothing inside `.git`, no dependencies.
        let too_deep = vec!["*"; usize::from(depth) + 2].join("/");
        let rules = filter(
            &[],
            &[
                &too_deep,
                "**/.git/*",
                ".git/*",
                "**/node_modules",
                "**/vendor",
            ],
        )?;
        let walk = async {
            let mut trees = Vec::new();
            for root in roots {
                let listing = match source.list(conn, root, &rules, &ctx.cancel).await {
                    Ok(l) => l.entries,
                    // A typical root that does not exist on this server.
                    Err(e)
                        if matches!(
                            e.kind,
                            ConnectorErrorKind::NotFound | ConnectorErrorKind::PermissionDenied
                        ) =>
                    {
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                futures::pin_mut!(listing);
                while let Some(entry) = listing.next().await {
                    let Ok(entry) = entry else { continue };
                    let rel = entry.relative.replace('\\', "/");
                    if (rel == ".git" || rel.ends_with("/.git"))
                        && let Some(tree) = join(root, &rel).ok().as_ref().and_then(work_tree_of)
                    {
                        trees.push(tree);
                    }
                }
            }
            Ok(trees)
        };
        let mut trees = tokio::time::timeout(DETECT_TIMEOUT, walk)
            .await
            .map_err(|_| {
                ConnectorError::new(ConnectorErrorKind::Timeout, "detection took too long")
            })??;
        trees.sort();
        trees.dedup();
        Ok(trees)
    }

    async fn locate(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
        _ctx: &TransferContext,
    ) -> Result<Option<RemotePath>, ConnectorError> {
        let source = self.source(conn)?;
        let mut current = Some(path.clone());
        while let Some(dir) = current {
            match source.read_dir(conn, &dir).await {
                Ok(entries) => {
                    if entries.iter().any(|e| {
                        e.relative.trim_end_matches('/') == ".git"
                            || e.path.trim_end_matches('/').ends_with("/.git")
                    }) {
                        return Ok(Some(dir));
                    }
                }
                Err(e)
                    if matches!(
                        e.kind,
                        ConnectorErrorKind::NotFound | ConnectorErrorKind::PermissionDenied
                    ) => {}
                Err(e) => return Err(e),
            }
            current = parent(&dir);
        }
        Ok(None)
    }

    async fn status(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        ctx: &TransferContext,
    ) -> Result<GitStatusDto, ConnectorError> {
        let git = self.mirror(conn, repo, ctx).await?;
        let dir = git.clone();
        let (mut snapshot, index, head) = blocking(move || {
            let snapshot = git_readonly::status(&dir)?;
            let index = git_readonly::index_entries(&dir)?;
            let head = match &snapshot.head {
                Some(id) => git_readonly::commit(&dir, id).ok(),
                None => None,
            };
            Ok((snapshot, index, head))
        })
        .await?;
        let (worktree, cut) = self.worktree(conn, repo, ctx).await?;
        let (mut changes, truncated) = git_readonly::probable_changes(&index, &worktree);
        if cut {
            // A partial listing cannot tell a deleted file from an unlisted one.
            changes.retain(|c| c.change != arka_engines::git_cli::ChangeKind::Deleted);
        }
        snapshot.entries = changes;
        snapshot.truncated = truncated || cut;
        let head = head.map(|d| convert::detail(d, false).commit);
        Ok(convert::status(snapshot, head, GitModeDto::ReadOnly))
    }

    async fn graph(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        page: GraphPage,
        ctx: &TransferContext,
    ) -> Result<GitGraphDto, ConnectorError> {
        let git = self.mirror(conn, repo, ctx).await?;
        let graph = blocking(move || git_readonly::graph(&git, page.skip, page.limit)).await?;
        Ok(convert::graph(graph, page.skip))
    }

    async fn commit(
        &self,
        conn: &ResolvedAccess,
        repo: &RemotePath,
        id: &CommitId,
        ctx: &TransferContext,
    ) -> Result<GitCommitDetailDto, ConnectorError> {
        let git = self.mirror(conn, repo, ctx).await?;
        let id = id.to_string();
        let detail = blocking(move || git_readonly::commit(&git, &id)).await?;
        Ok(convert::detail(detail, false))
    }
}

fn parent(path: &RemotePath) -> Option<RemotePath> {
    if path.is_root() {
        return None;
    }
    let (head, _) = path.as_str().rsplit_once('/')?;
    RemotePath::new(if head.is_empty() { "/" } else { head }).ok()
}
