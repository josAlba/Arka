//! A downloaded `.git` folder read with `gix` (no `git` binary, no network, no worktree).
//! Synchronous: callers run it in `spawn_blocking`.

use std::collections::HashMap;
use std::path::Path;

use gix::bstr::ByteSlice;
use gix::refs::Category;
use gix::revision::walk::Sorting;

use crate::common::{EngineError, Result};
use crate::git_cli::{
    ChangeKind, CommitDetails, GitRef, GraphCommit, GraphPage, MAX_STATUS_ENTRIES, RefKind,
    StatusEntry, StatusSnapshot,
};

fn gix_err(context: &str) -> impl Fn(gix::Error) -> EngineError + '_ {
    move |e| EngineError::Protocol(format!("git ({context}): {e}"))
}

/// Opens `git_dir` (the `.git` folder) without reading any global configuration.
fn open(git_dir: &Path) -> Result<gix::Repository> {
    if !git_dir.join("HEAD").is_file() {
        return Err(EngineError::NotFound(format!(
            "{}: not a git repository",
            git_dir.display()
        )));
    }
    gix::open_opts(git_dir, gix::open::Options::isolated())
        .map_err(|e| EngineError::NotFound(format!("{}: {e}", git_dir.display())))
}

/// Branch, `HEAD`, upstream and ahead/behind. The changes are not read here (see
/// [`probable_changes`]).
pub fn status(git_dir: &Path) -> Result<StatusSnapshot> {
    let repo = open(git_dir)?;
    let head = repo.head().map_err(gix_err("HEAD"))?;
    let branch_ref = head.referent_name().map(ToOwned::to_owned);
    let head_id = head.id().map(gix::Id::detach);
    let mut snapshot = StatusSnapshot {
        branch: branch_ref.as_ref().map(|n| n.shorten().to_string()),
        head: head_id.map(|id| id.to_string()),
        probable: true,
        ..StatusSnapshot::default()
    };
    if let (Some(name), Some(head_id)) = (branch_ref, head_id)
        && let Some(Ok(upstream)) =
            repo.branch_remote_tracking_ref_name(name.as_ref(), gix::remote::Direction::Fetch)
    {
        snapshot.upstream = Some(upstream.shorten().to_string());
        if let Ok(mut reference) = repo.find_reference(upstream.as_ref())
            && let Ok(up) = reference.peel_to_id()
        {
            let up = up.detach();
            snapshot.ahead = count(&repo, head_id, up)?;
            snapshot.behind = count(&repo, up, head_id)?;
        }
    }
    Ok(snapshot)
}

/// Commits reachable from `from` and not from `hidden`.
fn count(repo: &gix::Repository, from: gix::ObjectId, hidden: gix::ObjectId) -> Result<u32> {
    let walk = repo
        .rev_walk([from])
        .with_hidden([hidden])
        .all()
        .map_err(gix_err("walk"))?;
    let mut n = 0u32;
    for info in walk {
        info.map_err(gix_err("walk"))?;
        n = n.saturating_add(1);
    }
    Ok(n)
}

/// Every branch and tag, peeled to its commit.
fn refs(repo: &gix::Repository) -> Result<Vec<GitRef>> {
    let mut out = Vec::new();
    let platform = repo.references().map_err(gix_err("refs"))?;
    for reference in platform.all().map_err(gix_err("refs"))? {
        let Ok(mut reference) = reference else {
            continue;
        };
        let full = reference.name().to_owned();
        let Some((category, short)) = full.as_ref().category_and_short_name() else {
            continue;
        };
        let kind = match category {
            Category::LocalBranch => RefKind::Local,
            Category::RemoteBranch if !short.ends_with_str("/HEAD") => RefKind::Remote,
            Category::Tag => RefKind::Tag,
            _ => continue,
        };
        let Ok(id) = reference.peel_to_id() else {
            continue;
        };
        let id = id.detach();
        if repo.find_commit(id).is_err() {
            continue;
        }
        let upstream = (kind == RefKind::Local)
            .then(|| {
                repo.branch_remote_tracking_ref_name(full.as_ref(), gix::remote::Direction::Fetch)
            })
            .flatten()
            .and_then(Result::ok)
            .map(|u| u.shorten().to_string());
        out.push(GitRef {
            name: short.to_string(),
            kind,
            target: id.to_string(),
            upstream,
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

fn graph_commit(info: &gix::revision::walk::Info<'_>) -> Result<GraphCommit> {
    let commit = info.object().map_err(gix_err("commit"))?;
    let author = commit.author().map_err(gix_err("author"))?;
    let summary = commit
        .message()
        .map(|m| m.summary().to_string())
        .unwrap_or_default();
    Ok(GraphCommit {
        id: info.id.to_string(),
        parents: commit.parent_ids().map(|p| p.to_string()).collect(),
        author_name: author.name.trim().to_str_lossy().into_owned(),
        author_email: author.email.trim().to_str_lossy().into_owned(),
        authored_at: author.time().map(|t| t.seconds).unwrap_or(0),
        summary,
    })
}

/// A page of the graph of every branch and tag, children before parents (`--date-order`).
pub fn graph(git_dir: &Path, skip: u32, limit: u32) -> Result<GraphPage> {
    let repo = open(git_dir)?;
    let head = repo.head().map_err(gix_err("HEAD"))?;
    let head_id = head.id().map(gix::Id::detach);
    let head_branch = head.referent_name().map(|n| n.shorten().to_string());
    let refs = refs(&repo)?;
    let mut tips: Vec<gix::ObjectId> = Vec::new();
    for target in refs.iter().map(|r| r.target.as_str()) {
        if let Ok(id) = gix::ObjectId::from_hex(target.as_bytes())
            && !tips.contains(&id)
        {
            tips.push(id);
        }
    }
    if let Some(id) = head_id
        && !tips.contains(&id)
    {
        tips.push(id);
    }
    let mut commits = Vec::new();
    let mut has_more = false;
    if !tips.is_empty() {
        let walk = repo
            .rev_walk(tips)
            .sorting(Sorting::DateOrder)
            .all()
            .map_err(gix_err("walk"))?;
        for (i, info) in walk.enumerate() {
            let info = info.map_err(gix_err("walk"))?;
            if i < skip as usize {
                continue;
            }
            if commits.len() == limit as usize {
                has_more = true;
                break;
            }
            commits.push(graph_commit(&info)?);
        }
    }
    Ok(GraphPage {
        commits,
        refs,
        head: head_id.map(|id| id.to_string()),
        head_branch,
        has_more,
    })
}

/// One commit by its full id (its message, author and committer). Read-only mode does not compare trees:
/// `files` stays empty.
pub fn commit(git_dir: &Path, id: &str) -> Result<CommitDetails> {
    let repo = open(git_dir)?;
    // The graph hands out full ids (abbreviated ones need `git` on the server).
    let found = gix::ObjectId::from_hex(id.trim().as_bytes())
        .map_err(|e| EngineError::InvalidInput(format!("{id}: {e}")))?;
    let commit = repo
        .find_commit(found)
        .map_err(|e| EngineError::NotFound(format!("{id}: {e}")))?;
    let author = commit.author().map_err(gix_err("author"))?;
    let committer = commit.committer().map_err(gix_err("committer"))?;
    Ok(CommitDetails {
        id: commit.id().to_string(),
        parents: commit.parent_ids().map(|p| p.to_string()).collect(),
        author_name: author.name.trim().to_str_lossy().into_owned(),
        author_email: author.email.trim().to_str_lossy().into_owned(),
        authored_at: author.time().map(|t| t.seconds).unwrap_or(0),
        committer_name: committer.name.trim().to_str_lossy().into_owned(),
        committer_email: committer.email.trim().to_str_lossy().into_owned(),
        committed_at: committer.time().map(|t| t.seconds).unwrap_or(0),
        message: commit
            .message_raw_sloppy()
            .to_str_lossy()
            .trim_end()
            .to_owned(),
        files: Vec::new(),
    })
}

/// How far a listed date may be from the index: FTP `LIST` gives minutes (or only the day
/// for old files), so a date with no seconds (or no time) is compared at that precision.
const fn tolerance(listed: i64) -> i64 {
    if listed % 86_400 == 0 {
        86_400
    } else if listed % 60 == 0 {
        60
    } else {
        1
    }
}

/// One entry of `.git/index`: what `git status` compares first (size and modification time).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    pub path: String,
    /// Bytes (capped by git at `u32`).
    pub size: u32,
    /// Seconds since the Unix epoch.
    pub mtime: u32,
}

/// The entries of `.git/index` (empty when there is none yet).
pub fn index_entries(git_dir: &Path) -> Result<Vec<IndexEntry>> {
    if !git_dir.join("index").is_file() {
        return Ok(Vec::new());
    }
    let repo = open(git_dir)?;
    let index = repo.open_index().map_err(gix_err("index"))?;
    Ok(index
        .entries()
        .iter()
        .map(|e| IndexEntry {
            path: e.path(&index).to_str_lossy().into_owned(),
            size: e.stat.size,
            mtime: e.stat.mtime.secs,
        })
        .collect())
}

/// A file of the working tree as listed on the server: `(relative path, size, mtime)`.
pub type WorktreeFile = (String, u64, Option<i64>);

/// The changes `git status` would probably report, from the quick check only: a tracked file
/// whose size or date differs is *modified*, one that is gone is *deleted*. Untracked files
/// are not guessed (that needs the ignore rules). Dates are compared at the precision of the
/// listing ([`tolerance`]), and a listing without dates only compares sizes.
#[must_use]
pub fn probable_changes(
    index: &[IndexEntry],
    worktree: &[WorktreeFile],
) -> (Vec<StatusEntry>, bool) {
    let listed: HashMap<&str, (u64, Option<i64>)> = worktree
        .iter()
        .map(|(p, s, m)| (p.as_str(), (*s, *m)))
        .collect();
    let mut entries = Vec::new();
    let mut truncated = false;
    for entry in index {
        let change = match listed.get(entry.path.as_str()) {
            None => Some(ChangeKind::Deleted),
            Some((size, mtime)) => {
                let size_differs = u64::from(entry.size) != (*size & u64::from(u32::MAX));
                let date_differs =
                    mtime.is_some_and(|m| (m - i64::from(entry.mtime)).abs() > tolerance(m));
                (size_differs || date_differs).then_some(ChangeKind::Modified)
            }
        };
        if let Some(change) = change {
            if entries.len() == MAX_STATUS_ENTRIES {
                truncated = true;
                break;
            }
            entries.push(StatusEntry {
                path: entry.path.clone(),
                orig_path: None,
                change,
                staged: false,
            });
        }
    }
    (entries, truncated)
}
