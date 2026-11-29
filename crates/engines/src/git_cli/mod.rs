//! `git` on a server (SSH exec) or on this computer (SDD §6.14, Commands mode): fixed
//! commands with escaped arguments ([`crate::ssh_exec`]), machine formats (`-z`, porcelain
//! v2, unit separators) and English messages (`LC_ALL=C`).
//!
//! Callers validate branch names and commit ids before they get here (domain value
//! objects); every argument a user controls still goes after the options and, where git
//! allows it, before a `--`.

mod model;
mod parse;

use std::time::Duration;

use async_trait::async_trait;

pub use model::{
    ChangeKind, ChangedFile, CommitDetails, GitRef, GraphCommit, GraphPage, MAX_STATUS_ENTRIES,
    RefKind, StatusEntry, StatusSnapshot,
};
pub use parse::{
    parse_commit, parse_log, parse_name_status, parse_numstat, parse_refs, parse_status,
    parse_version,
};

use crate::common::{CancellationToken, EngineError, Result};
use crate::ssh_exec::{ExecLimits, ExecOutput, ExecRequest, SshExec, native_path, run_local};

/// Runs a request somewhere (a server or this computer).
#[async_trait]
pub trait Exec: Send + Sync {
    async fn exec(
        &self,
        request: &ExecRequest,
        limits: &ExecLimits,
        cancel: &CancellationToken,
    ) -> Result<ExecOutput>;

    /// Whether the requests run on this computer: detection then walks the folders itself
    /// (there is no `find` on Windows).
    fn is_local(&self) -> bool {
        false
    }
}

#[async_trait]
impl Exec for SshExec {
    async fn exec(
        &self,
        request: &ExecRequest,
        limits: &ExecLimits,
        cancel: &CancellationToken,
    ) -> Result<ExecOutput> {
        self.run(request, limits, cancel).await
    }
}

/// This computer.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalExec;

#[async_trait]
impl Exec for LocalExec {
    async fn exec(
        &self,
        request: &ExecRequest,
        limits: &ExecLimits,
        cancel: &CancellationToken,
    ) -> Result<ExecOutput> {
        run_local(request, limits, cancel).await
    }

    fn is_local(&self) -> bool {
        true
    }
}

/// Folders never searched for repositories (the `-prune` of the `find` used over SSH).
const SKIPPED_FOLDERS: [&str; 2] = ["node_modules", "vendor"];

/// [`GitCli::detect`] on this computer: the same walk as `find … -maxdepth <depth + 1>`, in
/// Rust (Windows has no such `find`). Symbolic links are not followed, missing or unreadable
/// folders are skipped, and each tree is reported in the form of its root (`C:/x\www\shop`
/// for the root `/C:/x` on Windows, which `RemotePath` reads back as `/C:/x/www/shop`).
async fn detect_local(
    roots: &[String],
    depth: u8,
    cancel: &CancellationToken,
) -> Result<Vec<String>> {
    let roots = roots.to_vec();
    let cancel = cancel.clone();
    let max_depth = usize::from(depth) + 1;
    let deadline = std::time::Instant::now() + DETECT_TIMEOUT;
    let mut trees = tokio::task::spawn_blocking(move || {
        let mut trees = Vec::new();
        for root in &roots {
            walk_for_git(
                std::path::Path::new(&native_path(root)),
                max_depth,
                &cancel,
                deadline,
                &mut trees,
            )?;
        }
        Ok::<_, EngineError>(trees)
    })
    .await
    .map_err(|e| EngineError::Internal(format!("detect: {e}")))??;
    trees.sort();
    trees.dedup();
    Ok(trees)
}

fn walk_for_git(
    root: &std::path::Path,
    max_depth: usize,
    cancel: &CancellationToken,
    deadline: std::time::Instant,
    trees: &mut Vec<String>,
) -> Result<()> {
    let mut pending = vec![(root.to_path_buf(), 0usize)];
    while let Some((path, level)) = pending.pop() {
        if cancel.is_cancelled() {
            return Err(EngineError::Cancelled);
        }
        if std::time::Instant::now() > deadline {
            return Err(EngineError::Timeout(format!(
                "detection did not finish after {}s",
                DETECT_TIMEOUT.as_secs()
            )));
        }
        // Not followed: a link is never walked (like `find` without `-L`).
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if SKIPPED_FOLDERS.contains(&name) {
            continue;
        }
        if name == ".git" {
            let tree = path.parent().unwrap_or(&path);
            trees.push(tree.to_string_lossy().into_owned());
            continue;
        }
        if !meta.is_dir() || level >= max_depth {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&path) else {
            continue;
        };
        for entry in entries.flatten() {
            pending.push((entry.path(), level + 1));
        }
    }
    Ok(())
}

/// Reads are quick; network operations get minutes.
pub const READ_TIMEOUT: Duration = Duration::from_secs(30);
pub const NETWORK_TIMEOUT: Duration = Duration::from_secs(300);
/// Detection walks folders: bounded in time.
pub const DETECT_TIMEOUT: Duration = Duration::from_secs(20);

/// Commits listed as lost by a reset preview.
pub const MAX_LOST_LISTED: usize = 50;

/// What a working tree would lose.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Impact {
    pub modified: Vec<String>,
    pub untracked: Vec<String>,
    /// `(id, summary)`, newest first.
    pub lost: Vec<(String, String)>,
    pub lost_total: u32,
    pub target: Option<String>,
    pub incoming: u32,
}

/// The operations of SDD §6.14 (already validated by the caller).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Fetch,
    Pull(PullMode),
    Checkout { branch: String, force: bool },
    ResetHard { to: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PullMode {
    FastForwardOnly,
    Merge,
    Rebase,
}

/// How an operation moved `HEAD`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub from: Option<String>,
    pub to: Option<String>,
    /// What git printed (trimmed, at most a few KB).
    pub output: String,
}

/// `git` through an executor.
pub struct GitCli<'a, E: Exec + ?Sized> {
    exec: &'a E,
    program: String,
}

impl<'a, E: Exec + ?Sized> GitCli<'a, E> {
    #[must_use]
    pub fn new(exec: &'a E) -> Self {
        Self {
            exec,
            program: "git".to_owned(),
        }
    }

    /// Another `git` binary (an absolute path).
    #[must_use]
    pub fn with_program(mut self, program: impl Into<String>) -> Self {
        self.program = program.into();
        self
    }

    fn request(&self, repo: Option<&str>, args: &[&str]) -> ExecRequest {
        let mut all: Vec<String> = vec![
            "--no-pager".into(),
            "-c".into(),
            "color.ui=false".into(),
            "-c".into(),
            "core.fsmonitor=false".into(),
        ];
        if let Some(repo) = repo {
            // A drive path in its POSIX form (`/C:/…`) is given to git as `C:/…`.
            all.push("-C".into());
            all.push(native_path(repo));
        }
        all.extend(args.iter().map(|a| (*a).to_owned()));
        ExecRequest::new(&self.program, all)
    }

    async fn run_raw(
        &self,
        repo: Option<&str>,
        args: &[&str],
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<ExecOutput> {
        let limits = ExecLimits {
            timeout,
            ..ExecLimits::default()
        };
        self.exec
            .exec(&self.request(repo, args), &limits, cancel)
            .await
    }

    /// Runs and requires exit status 0.
    async fn run(
        &self,
        repo: Option<&str>,
        args: &[&str],
        timeout: Duration,
        cancel: &CancellationToken,
    ) -> Result<ExecOutput> {
        let out = self.run_raw(repo, args, timeout, cancel).await?;
        if out.success() {
            Ok(out)
        } else {
            Err(classify(&out))
        }
    }

    /// `git --version` → `2.43.0`.
    pub async fn version(&self, cancel: &CancellationToken) -> Result<String> {
        let out = self.run(None, &["--version"], READ_TIMEOUT, cancel).await?;
        parse_version(&out.stdout_text()).ok_or_else(|| {
            EngineError::Protocol(format!("unexpected answer: {}", out.stdout_text()))
        })
    }

    /// Working trees below `roots` (their `.git` is at most `depth + 1` levels down),
    /// skipping `node_modules` and `vendor`. Missing roots are ignored.
    pub async fn detect(
        &self,
        roots: &[String],
        depth: u8,
        cancel: &CancellationToken,
    ) -> Result<Vec<String>> {
        if roots.is_empty() {
            return Ok(Vec::new());
        }
        if self.exec.is_local() {
            return detect_local(roots, depth, cancel).await;
        }
        let max = (u32::from(depth) + 1).to_string();
        let mut args: Vec<String> = roots.to_vec();
        for a in [
            "-maxdepth",
            &max,
            "(",
            "-name",
            "node_modules",
            "-o",
            "-name",
            "vendor",
            ")",
            "-prune",
            "-o",
            "-name",
            ".git",
            "-print",
            "-prune",
        ] {
            args.push(a.to_owned());
        }
        let request = ExecRequest::new("find", args);
        let limits = ExecLimits {
            timeout: DETECT_TIMEOUT,
            max_output: 1024 * 1024,
        };
        let out = self.exec.exec(&request, &limits, cancel).await?;
        // `find` exits with 1 when a root is missing or unreadable: the rest still counts.
        if !matches!(out.status, Some(0 | 1)) && !out.truncated {
            return Err(EngineError::Protocol(format!(
                "find failed: {}",
                out.stderr_text()
            )));
        }
        let mut trees: Vec<String> = out
            .stdout_text()
            .lines()
            .filter_map(|l| l.strip_suffix("/.git"))
            .map(|t| {
                if t.is_empty() {
                    "/".to_owned()
                } else {
                    t.to_owned()
                }
            })
            .collect();
        trees.sort();
        trees.dedup();
        Ok(trees)
    }

    /// The login folder (`pwd` with no working folder).
    pub async fn home(&self, cancel: &CancellationToken) -> Result<String> {
        let out = self
            .exec
            .exec(
                &ExecRequest::new("pwd", [""; 0]),
                &ExecLimits::default(),
                cancel,
            )
            .await?;
        let home = out.stdout_text().trim().to_owned();
        if out.success() && home.starts_with('/') {
            Ok(home)
        } else {
            Err(EngineError::Protocol("pwd: no login folder".to_owned()))
        }
    }

    /// The top of the working tree that contains `path` (`None`: not in a repository).
    pub async fn toplevel(&self, path: &str, cancel: &CancellationToken) -> Result<Option<String>> {
        let out = self
            .run_raw(
                Some(path),
                &["rev-parse", "--show-toplevel"],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        if !out.success() {
            return match classify(&out) {
                EngineError::NotFound(_) => Ok(None),
                other => Err(other),
            };
        }
        let top = out.stdout_text().trim().to_owned();
        Ok((!top.is_empty()).then_some(top))
    }

    pub async fn status(&self, repo: &str, cancel: &CancellationToken) -> Result<StatusSnapshot> {
        let out = self
            .run(
                Some(repo),
                &[
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "-z",
                    "--untracked-files=normal",
                ],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        let mut status = parse_status(&out.stdout)?;
        status.truncated |= out.truncated;
        Ok(status)
    }

    /// A page of the graph of every branch and tag (`--date-order`: never a parent before
    /// its children), with the refs and `HEAD`.
    pub async fn graph(
        &self,
        repo: &str,
        skip: u32,
        limit: u32,
        cancel: &CancellationToken,
    ) -> Result<GraphPage> {
        let skip_arg = format!("--skip={skip}");
        let count_arg = format!("--max-count={}", limit.saturating_add(1));
        let log = self
            .run_raw(
                Some(repo),
                &[
                    "log",
                    "--exclude=refs/stash",
                    "--all",
                    "--date-order",
                    "-z",
                    &skip_arg,
                    &count_arg,
                    "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s",
                ],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        // An empty repository has no commits: `log` fails, the page is empty.
        let mut commits = if log.success() {
            parse_log(&log.stdout)?
        } else if log.stderr_text().contains("does not have any commits") {
            Vec::new()
        } else {
            return Err(classify(&log));
        };
        let has_more = commits.len() > limit as usize;
        commits.truncate(limit as usize);
        let refs = self
            .run(
                Some(repo),
                &[
                    "for-each-ref",
                    "--format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(upstream:short)",
                    "refs/heads",
                    "refs/remotes",
                    "refs/tags",
                ],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        let head = self.head(repo, cancel).await?;
        let head_branch = self.head_branch(repo, cancel).await?;
        Ok(GraphPage {
            commits,
            refs: parse_refs(&refs.stdout_text()),
            head,
            head_branch,
            has_more,
        })
    }

    /// The commit of `HEAD` (`None` before the first commit).
    pub async fn head(&self, repo: &str, cancel: &CancellationToken) -> Result<Option<String>> {
        let out = self
            .run_raw(
                Some(repo),
                &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        Ok(out
            .success()
            .then(|| out.stdout_text().trim().to_owned())
            .filter(|s| !s.is_empty()))
    }

    async fn head_branch(&self, repo: &str, cancel: &CancellationToken) -> Result<Option<String>> {
        let out = self
            .run_raw(
                Some(repo),
                &["symbolic-ref", "--quiet", "--short", "HEAD"],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        Ok(out
            .success()
            .then(|| out.stdout_text().trim().to_owned())
            .filter(|s| !s.is_empty()))
    }

    /// One commit, without its files (the header of the view).
    pub async fn summary(
        &self,
        repo: &str,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<GraphCommit> {
        let spec = format!("{id}^{{commit}}");
        let out = self
            .run(
                Some(repo),
                &[
                    "log",
                    "-1",
                    "-z",
                    "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s",
                    &spec,
                    "--",
                ],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        parse_log(&out.stdout)?
            .into_iter()
            .next()
            .ok_or_else(|| EngineError::NotFound(format!("{id}: unknown commit")))
    }

    /// One commit with the files it changed against its first parent.
    pub async fn commit(
        &self,
        repo: &str,
        id: &str,
        cancel: &CancellationToken,
    ) -> Result<CommitDetails> {
        let spec = format!("{id}^{{commit}}");
        let out = self
            .run(
                Some(repo),
                &[
                    "show",
                    "-s",
                    "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%B",
                    &spec,
                    "--",
                ],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        let mut details = parse_commit(&out.stdout_text())?;
        let full = details.id.clone();
        let mut args = vec!["diff-tree", "-r", "-M", "-z", "--no-commit-id"];
        let parent = details.parents.first().cloned();
        match &parent {
            Some(p) => args.push(p),
            None => args.push("--root"),
        }
        args.push(&full);
        let mut numstat = args.clone();
        numstat.insert(1, "--numstat");
        let mut names = args;
        names.insert(1, "--name-status");
        let stats = self.run(Some(repo), &numstat, READ_TIMEOUT, cancel).await?;
        let kinds = self.run(Some(repo), &names, READ_TIMEOUT, cancel).await?;
        details.files = merge_files(
            parse_name_status(&kinds.stdout),
            &parse_numstat(&stats.stdout),
        );
        Ok(details)
    }

    /// What `operation` would change (nothing runs on the working tree).
    pub async fn preview(
        &self,
        repo: &str,
        operation: &Operation,
        cancel: &CancellationToken,
    ) -> Result<Impact> {
        let status = self.status(repo, cancel).await?;
        let (untracked, modified): (Vec<_>, Vec<_>) = status
            .entries
            .iter()
            .partition(|e| e.change == ChangeKind::Untracked);
        let mut impact = Impact {
            modified: modified.into_iter().map(|e| e.path.clone()).collect(),
            untracked: untracked.into_iter().map(|e| e.path.clone()).collect(),
            ..Impact::default()
        };
        match operation {
            Operation::Fetch => {}
            Operation::Pull(_) => impact.incoming = status.behind,
            Operation::Checkout { branch, .. } => {
                impact.target = self.resolve(repo, branch, cancel).await?;
            }
            Operation::ResetHard { to } => {
                let target = self
                    .resolve(repo, to, cancel)
                    .await?
                    .ok_or_else(|| EngineError::NotFound(format!("{to}: unknown commit or ref")))?;
                if status.head.is_some() {
                    let range = format!("{target}..HEAD");
                    let count = self
                        .run(
                            Some(repo),
                            &["rev-list", "--count", &range, "--"],
                            READ_TIMEOUT,
                            cancel,
                        )
                        .await?;
                    impact.lost_total = count.stdout_text().trim().parse().unwrap_or(0);
                    let max = format!("--max-count={MAX_LOST_LISTED}");
                    let lost = self
                        .run(
                            Some(repo),
                            &[
                                "log",
                                "-z",
                                &max,
                                "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s",
                                &range,
                                "--",
                            ],
                            READ_TIMEOUT,
                            cancel,
                        )
                        .await?;
                    impact.lost = parse_log(&lost.stdout)?
                        .into_iter()
                        .map(|c| (c.id, c.summary))
                        .collect();
                }
                impact.target = Some(target);
            }
        }
        Ok(impact)
    }

    /// `rev-parse` of a validated ref or commit (`None`: unknown).
    async fn resolve(
        &self,
        repo: &str,
        name: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>> {
        // A branch only on the remote: `checkout` creates it from `origin/<name>`.
        for candidate in [name.to_owned(), format!("origin/{name}")] {
            let spec = format!("{candidate}^{{commit}}");
            let out = self
                .run_raw(
                    Some(repo),
                    &["rev-parse", "--verify", "--quiet", &spec],
                    READ_TIMEOUT,
                    cancel,
                )
                .await?;
            if out.success() {
                return Ok(Some(out.stdout_text().trim().to_owned()));
            }
        }
        Ok(None)
    }

    /// `git stash push --include-untracked -m <message>`; `false` when there was nothing
    /// to save.
    pub async fn stash(
        &self,
        repo: &str,
        message: &str,
        cancel: &CancellationToken,
    ) -> Result<bool> {
        let out = self
            .run(
                Some(repo),
                &["stash", "push", "--include-untracked", "-m", message],
                READ_TIMEOUT,
                cancel,
            )
            .await?;
        Ok(!out.stdout_text().contains("No local changes to save"))
    }

    /// Runs the operation and reports how `HEAD` moved.
    pub async fn apply(
        &self,
        repo: &str,
        operation: &Operation,
        cancel: &CancellationToken,
    ) -> Result<Applied> {
        let from = self.head(repo, cancel).await?;
        let args: Vec<&str> = match operation {
            Operation::Fetch => vec!["fetch", "--prune", "--no-recurse-submodules"],
            Operation::Pull(PullMode::FastForwardOnly) => {
                vec!["pull", "--ff-only", "--no-recurse-submodules"]
            }
            Operation::Pull(PullMode::Merge) => {
                vec![
                    "pull",
                    "--no-rebase",
                    "--no-edit",
                    "--no-recurse-submodules",
                ]
            }
            Operation::Pull(PullMode::Rebase) => {
                vec!["pull", "--rebase", "--no-recurse-submodules"]
            }
            Operation::Checkout {
                branch,
                force: false,
            } => vec!["checkout", branch.as_str(), "--"],
            Operation::Checkout {
                branch,
                force: true,
            } => vec!["checkout", "-f", branch.as_str(), "--"],
            Operation::ResetHard { to } => vec!["reset", "--hard", to.as_str(), "--"],
        };
        let timeout = match operation {
            Operation::Fetch | Operation::Pull(_) => NETWORK_TIMEOUT,
            _ => READ_TIMEOUT,
        };
        let out = self.run(Some(repo), &args, timeout, cancel).await?;
        let to = self.head(repo, cancel).await?;
        let mut output = format!("{}\n{}", out.stdout_text().trim(), out.stderr_text());
        output = output.trim().chars().take(4000).collect();
        Ok(Applied { from, to, output })
    }
}

/// Joins `--name-status` (kinds) and `--numstat` (line counts) of the same diff.
fn merge_files(
    kinds: Vec<ChangedFile>,
    stats: &[(String, Option<u32>, Option<u32>)],
) -> Vec<ChangedFile> {
    kinds
        .into_iter()
        .map(|mut f| {
            if let Some((_, add, del)) = stats.iter().find(|(p, _, _)| *p == f.path) {
                f.additions = *add;
                f.deletions = *del;
            }
            f
        })
        .collect()
}

/// The error of a failed `git` run, classified for the UI.
#[must_use]
pub fn classify(out: &ExecOutput) -> EngineError {
    let stderr = out.stderr_text();
    let lower = stderr.to_ascii_lowercase();
    let short: String = stderr.chars().take(600).collect();
    if out.status == Some(127) || lower.contains("command not found") && lower.contains("git") {
        EngineError::NotFound("git: command not found on the server".to_owned())
    } else if lower.contains("not a git repository") || lower.contains("cannot change to") {
        EngineError::NotFound(format!("git: {short}"))
    } else if lower.contains("dubious ownership") {
        EngineError::PermissionDenied(format!(
            "git: the repository belongs to another user (safe.directory): {short}"
        ))
    } else if lower.contains("permission denied (publickey")
        || lower.contains("authentication failed")
        || lower.contains("could not read username")
        || lower.contains("terminal prompts disabled")
    {
        EngineError::Auth(format!("git remote: {short}"))
    } else if lower.contains("permission denied") {
        EngineError::PermissionDenied(format!("git: {short}"))
    } else if lower.contains("could not resolve host")
        || lower.contains("connection timed out")
        || lower.contains("connection refused")
        || lower.contains("unable to access")
    {
        EngineError::Network(format!("git remote: {short}"))
    } else if lower.contains("index.lock") {
        EngineError::Lock(format!("git: {short}"))
    } else {
        EngineError::Protocol(format!(
            "git exited with {}: {short}",
            out.status
                .map_or_else(|| "a signal".to_owned(), |s| s.to_string())
        ))
    }
}

#[cfg(test)]
mod tests;
