//! What Arka reads of a repository, whatever reads it: `git` on the server
//! ([`crate::git_cli`]) or the downloaded `.git` folder ([`crate::git_readonly`]).

/// Kind of a change of the working tree or of a commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChangeKind {
    Modified,
    Added,
    Deleted,
    Renamed,
    Copied,
    TypeChanged,
    Untracked,
    Conflicted,
}

impl ChangeKind {
    /// From a letter of `git status` / `diff --name-status` (`M`, `A`, `D`, `R`, `C`, `T`,
    /// `U`).
    #[must_use]
    pub const fn from_letter(letter: u8) -> Option<Self> {
        Some(match letter {
            b'M' => Self::Modified,
            b'A' => Self::Added,
            b'D' => Self::Deleted,
            b'R' => Self::Renamed,
            b'C' => Self::Copied,
            b'T' => Self::TypeChanged,
            b'U' => Self::Conflicted,
            _ => return None,
        })
    }
}

/// One changed path of the working tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusEntry {
    pub path: String,
    /// The path before a rename or copy.
    pub orig_path: Option<String>,
    pub change: ChangeKind,
    /// The change is in the index (staged).
    pub staged: bool,
}

/// The state of the working tree and of the current branch.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StatusSnapshot {
    /// `None`: detached `HEAD`.
    pub branch: Option<String>,
    /// `None`: no commit yet.
    pub head: Option<String>,
    /// Short name of the upstream (`origin/main`).
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    pub entries: Vec<StatusEntry>,
    /// More entries than [`MAX_STATUS_ENTRIES`].
    pub truncated: bool,
    /// The changes are guessed from the sizes and dates of the files (read-only mode).
    pub probable: bool,
}

/// Entries kept by a status (the rest is only counted as truncated).
pub const MAX_STATUS_ENTRIES: usize = 2000;

/// A commit of the graph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphCommit {
    pub id: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    /// Seconds since the Unix epoch.
    pub authored_at: i64,
    pub summary: String,
}

/// Kind of a ref of the graph.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RefKind {
    Local,
    Remote,
    Tag,
}

/// A branch or tag and the commit it points to (tags peeled).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRef {
    /// Short name (`main`, `origin/main`, `v1.0`).
    pub name: String,
    pub kind: RefKind,
    pub target: String,
    /// Short name of the upstream of a local branch.
    pub upstream: Option<String>,
}

/// A page of the graph, newest first (children before parents).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GraphPage {
    pub commits: Vec<GraphCommit>,
    pub refs: Vec<GitRef>,
    /// The commit of `HEAD`.
    pub head: Option<String>,
    /// The branch of `HEAD` (`None`: detached).
    pub head_branch: Option<String>,
    pub has_more: bool,
}

/// A file changed by a commit (against its first parent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub old_path: Option<String>,
    pub change: ChangeKind,
    /// `None` for binary files.
    pub additions: Option<u32>,
    pub deletions: Option<u32>,
}

/// Everything about one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDetails {
    pub id: String,
    pub parents: Vec<String>,
    pub author_name: String,
    pub author_email: String,
    pub authored_at: i64,
    pub committer_name: String,
    pub committer_email: String,
    pub committed_at: i64,
    pub message: String,
    /// Empty in read-only mode (the trees are not compared).
    pub files: Vec<ChangedFile>,
}
