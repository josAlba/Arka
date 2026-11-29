//! `git` on this computer ([`LocalExec`]) against real repositories with branches, a merge,
//! a tag and a remote. The same code runs over SSH (`tests/git_ssh.rs`, Docker).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;

use super::*;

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

fn write(dir: &Path, name: &str, text: &str) {
    std::fs::write(dir.join(name), text).unwrap();
}

/// `main`: c1 → c2 → merge(dev) ; `dev`: c1 → d1 ; tag `v1.0` on c2. `origin` is a bare
/// clone one commit ahead.
fn fixture() -> (tempfile::TempDir, String) {
    let tmp = tempfile::tempdir().unwrap();
    let repo = tmp.path().join("work").join("shop");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    write(&repo, "index.php", "<?php echo 1;\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Initial commit"]);
    git(&repo, &["checkout", "-q", "-b", "dev"]);
    write(&repo, "dev.txt", "dev\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Dev work"]);
    git(&repo, &["checkout", "-q", "main"]);
    write(&repo, "index.php", "<?php echo 2;\n");
    git(&repo, &["commit", "-q", "-am", "Second"]);
    git(&repo, &["tag", "-a", "v1.0", "-m", "release"]);
    git(&repo, &["merge", "-q", "--no-ff", "-m", "Merge dev", "dev"]);
    // A remote with one more commit.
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
    let other = tmp.path().join("other");
    git(
        tmp.path(),
        &[
            "clone",
            "-q",
            origin.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    write(&other, "remote.txt", "from the remote\n");
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "Remote change"]);
    git(&other, &["push", "-q", "origin", "main"]);
    // `git` reports the real path (`/private/var/…` on macOS).
    let top = std::fs::canonicalize(&repo).unwrap();
    (tmp, top.to_string_lossy().into_owned())
}

fn cancel() -> CancellationToken {
    CancellationToken::new()
}

/// The same folder, whatever the form git or the walk report it in (`C:/x/y`, `C:\x\y`
/// or `\\?\C:\x\y` on Windows).
fn same_path(a: &str, b: &str) -> bool {
    dunce::canonicalize(a).unwrap() == dunce::canonicalize(b).unwrap()
}

#[tokio::test]
async fn reads_version_detects_and_finds_the_top() {
    let (tmp, repo) = fixture();
    let cli = GitCli::new(&LocalExec);
    let version = cli.version(&cancel()).await.unwrap();
    assert!(version.starts_with('2'), "{version}");
    let root = dunce::canonicalize(tmp.path()).unwrap();
    std::fs::create_dir_all(root.join("work/node_modules/pkg/.git")).unwrap();
    let found = cli
        .detect(
            &[root.to_string_lossy().into_owned(), "/no/such/root".into()],
            4,
            &cancel(),
        )
        .await
        .unwrap();
    assert!(found.iter().any(|f| same_path(f, &repo)), "{found:?}");
    assert!(
        !found.iter().any(|f| f.contains("node_modules")),
        "{found:?}"
    );
    // The login folder of a server: `pwd` is a Unix program (Windows has none).
    #[cfg(unix)]
    assert!(cli.home(&cancel()).await.unwrap().starts_with('/'));
    let top = cli.toplevel(&repo, &cancel()).await.unwrap().unwrap();
    assert!(same_path(&top, &repo), "{top}");
    assert_eq!(
        cli.toplevel(&root.to_string_lossy(), &cancel())
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn status_graph_and_commit() {
    let (_tmp, repo) = fixture();
    let cli = GitCli::new(&LocalExec);
    write(Path::new(&repo), "index.php", "<?php echo 3;\n");
    write(Path::new(&repo), "notes.tmp", "x\n");
    let status = cli.status(&repo, &cancel()).await.unwrap();
    assert_eq!(status.branch.as_deref(), Some("main"));
    assert_eq!(status.upstream.as_deref(), Some("origin/main"));
    assert_eq!((status.ahead, status.behind), (0, 0), "not fetched yet");
    assert_eq!(status.entries.len(), 2);

    let page = cli.graph(&repo, 0, 50, &cancel()).await.unwrap();
    assert_eq!(page.commits.len(), 4);
    assert!(!page.has_more);
    assert_eq!(page.head_branch.as_deref(), Some("main"));
    let merge = &page.commits[0];
    assert_eq!(merge.summary, "Merge dev");
    assert_eq!(merge.parents.len(), 2);
    assert_eq!(page.head.as_deref(), Some(merge.id.as_str()));
    assert!(
        page.refs
            .iter()
            .any(|r| r.name == "dev" && r.kind == RefKind::Local)
    );
    let tag = page.refs.iter().find(|r| r.kind == RefKind::Tag).unwrap();
    let second = page.commits.iter().find(|c| c.summary == "Second").unwrap();
    assert_eq!(tag.target, second.id, "annotated tags are peeled");
    // Children always come before their parents.
    for (i, c) in page.commits.iter().enumerate() {
        for p in &c.parents {
            let at = page.commits.iter().position(|x| &x.id == p).unwrap();
            assert!(at > i);
        }
    }
    let first = cli.graph(&repo, 0, 2, &cancel()).await.unwrap();
    assert_eq!(first.commits.len(), 2);
    assert!(first.has_more);
    let rest = cli.graph(&repo, 2, 2, &cancel()).await.unwrap();
    assert_eq!(rest.commits.len(), 2);
    assert!(!rest.has_more);

    let summary = cli
        .summary(&repo, &second.id[..8], &cancel())
        .await
        .unwrap();
    assert_eq!(summary.id, second.id);
    assert_eq!(summary.summary, "Second");
    let detail = cli.commit(&repo, &second.id, &cancel()).await.unwrap();
    assert_eq!(detail.message, "Second");
    assert_eq!(detail.files.len(), 1);
    assert_eq!(detail.files[0].path, "index.php");
    assert_eq!(detail.files[0].additions, Some(1));
    let root = page.commits.last().unwrap();
    let initial = cli.commit(&repo, &root.id, &cancel()).await.unwrap();
    assert_eq!(initial.files[0].change, ChangeKind::Added);
    let missing = cli.commit(&repo, "0000000", &cancel()).await;
    assert!(missing.is_err());
}

#[tokio::test]
async fn previews_and_operations() {
    let (_tmp, repo) = fixture();
    let cli = GitCli::new(&LocalExec);
    let c = cancel();
    // Fetch brings the remote commit: the branch is one behind.
    let fetched = cli.apply(&repo, &Operation::Fetch, &c).await.unwrap();
    assert_eq!(fetched.from, fetched.to);
    let status = cli.status(&repo, &c).await.unwrap();
    assert_eq!(status.behind, 1);
    let pull = cli
        .preview(&repo, &Operation::Pull(PullMode::FastForwardOnly), &c)
        .await
        .unwrap();
    assert_eq!(pull.incoming, 1);
    let pulled = cli
        .apply(&repo, &Operation::Pull(PullMode::FastForwardOnly), &c)
        .await
        .unwrap();
    assert_ne!(pulled.from, pulled.to);
    assert!(Path::new(&repo).join("remote.txt").exists());

    // A local change: checkout carries it, reset loses it.
    write(Path::new(&repo), "index.php", "<?php echo 9;\n");
    write(Path::new(&repo), "scratch.txt", "x\n");
    let reset = Operation::ResetHard { to: "v1.0".into() };
    let impact = cli.preview(&repo, &reset, &c).await.unwrap();
    assert_eq!(impact.modified, ["index.php"]);
    assert_eq!(impact.untracked, ["scratch.txt"]);
    assert_eq!(
        impact.lost_total, 3,
        "merge, dev work and the remote change"
    );
    assert_eq!(impact.lost.len(), 3);
    assert!(impact.target.is_some());

    // Stash keeps the changes away; a second stash finds nothing.
    assert!(cli.stash(&repo, "arka: antes de reset", &c).await.unwrap());
    assert!(!cli.stash(&repo, "arka: antes de reset", &c).await.unwrap());
    let done = cli.apply(&repo, &reset, &c).await.unwrap();
    assert_eq!(done.to, impact.target);

    let checkout = Operation::Checkout {
        branch: "dev".into(),
        force: false,
    };
    let target = cli.preview(&repo, &checkout, &c).await.unwrap().target;
    let moved = cli.apply(&repo, &checkout, &c).await.unwrap();
    assert_eq!(moved.to, target);
    assert_eq!(
        cli.status(&repo, &c).await.unwrap().branch.as_deref(),
        Some("dev")
    );
    // A conflicting local change blocks a plain checkout; force wins.
    write(Path::new(&repo), "index.php", "<?php echo 'local';\n");
    let back = Operation::Checkout {
        branch: "main".into(),
        force: false,
    };
    let refused = cli.apply(&repo, &back, &c).await;
    assert!(
        matches!(refused, Err(EngineError::Protocol(_))),
        "{refused:?}"
    );
    let forced = Operation::Checkout {
        branch: "main".into(),
        force: true,
    };
    cli.apply(&repo, &forced, &c).await.unwrap();
    assert_eq!(cli.status(&repo, &c).await.unwrap().entries.len(), 0);
}

#[tokio::test]
async fn errors_are_classified() {
    let tmp = tempfile::tempdir().unwrap();
    let cli = GitCli::new(&LocalExec);
    let not_repo = cli.status(&tmp.path().to_string_lossy(), &cancel()).await;
    assert!(
        matches!(not_repo, Err(EngineError::NotFound(_))),
        "{not_repo:?}"
    );
    let empty = tmp.path().join("empty");
    std::fs::create_dir_all(&empty).unwrap();
    git(&empty, &["init", "-q", "-b", "main"]);
    let page = cli
        .graph(&empty.to_string_lossy(), 0, 10, &cancel())
        .await
        .unwrap();
    assert!(page.commits.is_empty());
    assert_eq!(page.head, None);
    let missing = GitCli::new(&LocalExec)
        .with_program("/no/such/git")
        .version(&cancel())
        .await;
    assert!(
        matches!(missing, Err(EngineError::NotFound(_))),
        "{missing:?}"
    );
    let out = ExecOutput {
        status: Some(128),
        stderr: b"fatal: detected dubious ownership in repository at '/srv/x'".to_vec(),
        ..ExecOutput::default()
    };
    assert!(matches!(classify(&out), EngineError::PermissionDenied(_)));
    let out = ExecOutput {
        status: Some(128),
        stderr:
            b"fatal: could not read Username for 'https://github.com': terminal prompts disabled"
                .to_vec(),
        ..ExecOutput::default()
    };
    assert!(matches!(classify(&out), EngineError::Auth(_)));
}
