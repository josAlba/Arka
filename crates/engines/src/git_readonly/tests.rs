//! `gix` over a real `.git` folder gives what `git` itself reports.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use super::*;
use crate::common::CancellationToken;
use crate::git_cli::{ChangeKind, GitCli, LocalExec, RefKind};

fn git(dir: &Path, args: &[&str]) {
    let out = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "Ana")
        .env("GIT_AUTHOR_EMAIL", "ana@example.com")
        .env("GIT_COMMITTER_NAME", "Ana")
        .env("GIT_COMMITTER_EMAIL", "ana@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn repo() -> (tempfile::TempDir, std::path::PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    // Without the `\\?\` prefix of Windows, which `git clone` takes for a host name.
    let repo = dunce::canonicalize(tmp.path()).unwrap().join("shop");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "First"]);
    git(&repo, &["checkout", "-q", "-b", "feature"]);
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Feature"]);
    git(&repo, &["checkout", "-q", "main"]);
    std::fs::write(repo.join("a.txt"), "a2\n").unwrap();
    git(&repo, &["commit", "-q", "-am", "Second"]);
    git(
        &repo,
        &["merge", "-q", "--no-ff", "-m", "Merge feature", "feature"],
    );
    git(&repo, &["tag", "-a", "v1", "-m", "one"]);
    // A packed history plus a loose commit on top.
    git(&repo, &["gc", "-q"]);
    std::fs::write(repo.join("c.txt"), "c\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "After gc"]);
    (tmp, repo)
}

#[tokio::test]
async fn gix_reads_what_git_reports() {
    let (_tmp, repo) = repo();
    let git_dir = repo.join(".git");
    let cli = GitCli::new(&LocalExec);
    let cancel = CancellationToken::new();
    let top = repo.to_string_lossy().into_owned();
    let expected = cli.graph(&top, 0, 100, &cancel).await.unwrap();
    let page = graph(&git_dir, 0, 100).unwrap();
    let ids =
        |p: &crate::git_cli::GraphPage| p.commits.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
    assert_eq!(ids(&page), ids(&expected), "same order as --date-order");
    assert_eq!(page.head, expected.head);
    assert_eq!(page.head_branch.as_deref(), Some("main"));
    assert_eq!(page.commits[0].summary, "After gc");
    let merge = page
        .commits
        .iter()
        .find(|c| c.summary == "Merge feature")
        .unwrap();
    assert_eq!(merge.parents.len(), 2);
    assert_eq!(merge.author_name, "Ana");
    let names = |p: &crate::git_cli::GraphPage| {
        let mut n: Vec<_> = p
            .refs
            .iter()
            .map(|r| (r.name.clone(), r.kind, r.target.clone()))
            .collect();
        n.sort_by(|a, b| a.0.cmp(&b.0));
        n
    };
    assert_eq!(names(&page), names(&expected));
    assert!(page.refs.iter().any(|r| r.kind == RefKind::Tag));
    let paged = graph(&git_dir, 1, 2).unwrap();
    assert_eq!(paged.commits.len(), 2);
    assert!(paged.has_more);
    assert_eq!(paged.commits[0].id, page.commits[1].id);

    let detail = commit(&git_dir, &merge.id).unwrap();
    assert!(commit(&git_dir, &merge.id[..10]).is_err(), "full ids only");
    assert_eq!(detail.id, merge.id);
    assert_eq!(detail.message, "Merge feature");
    assert!(detail.files.is_empty());
    assert!(commit(&git_dir, &"0".repeat(40)).is_err());

    let s = status(&git_dir).unwrap();
    assert_eq!(s.branch.as_deref(), Some("main"));
    assert_eq!(s.head, expected.head);
    assert!(s.probable);
}

#[test]
fn upstream_and_ahead_behind() {
    let (tmp, repo) = repo();
    let origin = tmp.path().join("origin.git");
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            "--bare",
            repo.to_str().unwrap(),
            origin.to_str().unwrap(),
        ],
    );
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&repo, &["fetch", "-q", "origin"]);
    git(
        &repo,
        &["branch", "-q", "--set-upstream-to=origin/main", "main"],
    );
    std::fs::write(repo.join("d.txt"), "d\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Local only"]);
    let s = status(&repo.join(".git")).unwrap();
    assert_eq!(s.upstream.as_deref(), Some("origin/main"));
    assert_eq!((s.ahead, s.behind), (1, 0));
    let page = graph(&repo.join(".git"), 0, 50).unwrap();
    let main = page.refs.iter().find(|r| r.name == "main").unwrap();
    assert_eq!(main.upstream.as_deref(), Some("origin/main"));
    assert!(
        page.refs
            .iter()
            .any(|r| r.name == "origin/main" && r.kind == RefKind::Remote)
    );
}

#[test]
fn the_index_tells_probable_changes() {
    let (_tmp, repo) = repo();
    let entries = index_entries(&repo.join(".git")).unwrap();
    let paths: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["a.txt", "b.txt", "c.txt"]);
    let listing: Vec<WorktreeFile> = entries
        .iter()
        .map(|e| (e.path.clone(), u64::from(e.size), Some(i64::from(e.mtime))))
        .collect();
    assert!(probable_changes(&entries, &listing).0.is_empty());
    // A listing in minutes (FTP `LIST`) is compared at that precision.
    let minutes: Vec<WorktreeFile> = listing
        .iter()
        .map(|(p, s, m)| (p.clone(), *s, m.map(|m| m - m % 60)))
        .collect();
    assert!(probable_changes(&entries, &minutes).0.is_empty());
    let mut changed = listing.clone();
    changed[0].1 += 1;
    changed.remove(1);
    changed[1].2 = None;
    let (found, truncated) = probable_changes(&entries, &changed);
    assert!(!truncated);
    let kinds: Vec<_> = found.iter().map(|e| (e.path.as_str(), e.change)).collect();
    assert_eq!(
        kinds,
        [
            ("a.txt", ChangeKind::Modified),
            ("b.txt", ChangeKind::Deleted)
        ]
    );
    let empty = tempfile::tempdir().unwrap();
    git(empty.path(), &["init", "-q"]);
    assert!(
        index_entries(&empty.path().join(".git"))
            .unwrap()
            .is_empty()
    );
    assert!(status(&empty.path().join("missing")).is_err());
    let unborn = graph(&empty.path().join(".git"), 0, 10).unwrap();
    assert!(unborn.commits.is_empty());
}
