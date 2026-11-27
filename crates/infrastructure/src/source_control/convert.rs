//! The engines' Git model (`arka_engines::git_cli`) as the DTOs of the Git view.

use arka_application::dto::timestamp;
use arka_application::source_control::dto::{
    GitChangeKindDto, GitChangedFileDto, GitCommitDetailDto, GitCommitDto, GitFileChangeDto,
    GitGraphDto, GitModeDto, GitRefDto, GitRefKindDto, GitStatusDto,
};
use arka_engines::git_cli::{
    ChangeKind, ChangedFile, CommitDetails, GitRef, GraphCommit, GraphPage, RefKind, StatusEntry,
    StatusSnapshot,
};
use chrono::DateTime;

pub(crate) fn at(seconds: i64) -> String {
    DateTime::from_timestamp(seconds, 0).map_or_else(String::new, timestamp)
}

pub(crate) const fn kind(k: ChangeKind) -> GitChangeKindDto {
    match k {
        ChangeKind::Modified => GitChangeKindDto::Modified,
        ChangeKind::Added => GitChangeKindDto::Added,
        ChangeKind::Deleted => GitChangeKindDto::Deleted,
        ChangeKind::Renamed => GitChangeKindDto::Renamed,
        ChangeKind::Copied => GitChangeKindDto::Copied,
        ChangeKind::TypeChanged => GitChangeKindDto::TypeChanged,
        ChangeKind::Untracked => GitChangeKindDto::Untracked,
        ChangeKind::Conflicted => GitChangeKindDto::Conflicted,
    }
}

pub(crate) fn commit(c: GraphCommit) -> GitCommitDto {
    GitCommitDto {
        id: c.id,
        parents: c.parents,
        author_name: c.author_name,
        author_email: c.author_email,
        authored_at: at(c.authored_at),
        summary: c.summary,
    }
}

fn change(e: StatusEntry) -> GitFileChangeDto {
    GitFileChangeDto {
        path: e.path,
        orig_path: e.orig_path,
        kind: kind(e.change),
        staged: e.staged,
    }
}

/// A status without its `repo_id` and with the `HEAD` commit given by the caller.
pub(crate) fn status(
    s: StatusSnapshot,
    head: Option<GitCommitDto>,
    mode: GitModeDto,
) -> GitStatusDto {
    GitStatusDto {
        repo_id: String::new(),
        mode,
        branch: s.branch,
        head,
        upstream: s.upstream,
        ahead: s.ahead,
        behind: s.behind,
        changes: s.entries.into_iter().map(change).collect(),
        changes_truncated: s.truncated,
        probable: s.probable,
    }
}

fn reference(r: GitRef) -> GitRefDto {
    GitRefDto {
        name: r.name,
        kind: match r.kind {
            RefKind::Local => GitRefKindDto::Local,
            RefKind::Remote => GitRefKindDto::Remote,
            RefKind::Tag => GitRefKindDto::Tag,
        },
        target: r.target,
        upstream: r.upstream,
    }
}

pub(crate) fn graph(p: GraphPage, skip: u32) -> GitGraphDto {
    GitGraphDto {
        commits: p.commits.into_iter().map(commit).collect(),
        refs: p.refs.into_iter().map(reference).collect(),
        head: p.head,
        head_branch: p.head_branch,
        has_more: p.has_more,
        skip,
    }
}

fn file(f: ChangedFile) -> GitChangedFileDto {
    GitChangedFileDto {
        path: f.path,
        old_path: f.old_path,
        kind: kind(f.change),
        additions: f.additions,
        deletions: f.deletions,
    }
}

pub(crate) fn detail(d: CommitDetails, files_available: bool) -> GitCommitDetailDto {
    let summary = d.message.lines().next().unwrap_or_default().to_owned();
    GitCommitDetailDto {
        commit: GitCommitDto {
            id: d.id,
            parents: d.parents,
            author_name: d.author_name,
            author_email: d.author_email,
            authored_at: at(d.authored_at),
            summary,
        },
        message: d.message,
        committer_name: d.committer_name,
        committer_email: d.committer_email,
        committed_at: at(d.committed_at),
        files: d.files.into_iter().map(file).collect(),
        files_available,
    }
}
