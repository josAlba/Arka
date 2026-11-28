//! `IgnoreRules` against the real `git check-ignore` and `git ls-files` on the same tree
//! (SDD §6.3.2). Skipped when `git` is not installed.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use arka_domain::tasks::{GITIGNORE_FILE, IgnoreRules, IgnoreTree};

/// `(ignore files: dir → text, files of the tree)`.
const IGNORE_FILES: &[(&str, &str)] = &[
    (
        "",
        "# root rules\n*.log\n!keep.log\n/top-only.txt\nbuild/\ncache/**\n!cache/keep.txt\n\
         node_modules\ndoc/*.tmp\n**/generated/**\nx**y\n[ab]?.bin\n[^q]z.dat\n\\#lit\n\
         trailing.txt   \nspace\\ .txt\nvendor/\n!vendor/\n",
    ),
    (
        "web",
        "!debug.log\n/local.txt\nsecret/\n*.php~\nassets/**/*.map\n",
    ),
    ("web/secret", "!*\n"),
    ("deep/a/b", "*\n!*.keep\n!sub/\n"),
];

const FILES: &[&str] = &[
    "a.log",
    "keep.log",
    "top-only.txt",
    "sub/top-only.txt",
    "build/out.o",
    "src/build/out.o",
    "build.txt",
    "cache/x",
    "cache/keep.txt",
    "cache/nested/y",
    "node_modules/pkg/index.js",
    "web/node_modules/pkg/index.js",
    "doc/a.tmp",
    "doc/sub/a.tmp",
    "src/generated/a.rs",
    "generated/b.rs",
    "xabcy",
    "x/y",
    "a1.bin",
    "c1.bin",
    "az.dat",
    "qz.dat",
    "#lit",
    "trailing.txt",
    "space .txt",
    "space.txt",
    "vendor/lib.php",
    "web/debug.log",
    "web/error.log",
    "web/local.txt",
    "web/sub/local.txt",
    "web/secret/key.pem",
    "web/index.php~",
    "web/index.php",
    "web/assets/js/app.js.map",
    "web/assets/app.js.map",
    "web/assets/app.js",
    "deep/a/b/file.txt",
    "deep/a/b/file.keep",
    "deep/a/b/sub/inner.txt",
    "deep/a/b/other/inner.keep",
    "deep/a/c.txt",
    "plain.txt",
];

fn git(dir: &Path, args: &[&str], stdin: Option<&str>) -> Option<String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("HOME", dir)
        .env("XDG_CONFIG_HOME", dir)
        .args(["-c", "core.ignorecase=false", "-c", "core.excludesFile="])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    if let Some(input) = stdin {
        child.stdin.take()?.write_all(input.as_bytes()).ok()?;
    } else {
        drop(child.stdin.take());
    }
    let out = child.wait_with_output().ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn dirs_of(files: &[&str]) -> BTreeSet<String> {
    let mut dirs = BTreeSet::new();
    for f in files {
        let mut prefix = String::new();
        let parts: Vec<_> = f.split('/').collect();
        for part in &parts[..parts.len() - 1] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(part);
            dirs.insert(prefix.clone());
        }
    }
    dirs
}

#[test]
fn matches_git_check_ignore_and_ls_files() {
    if git(Path::new("."), &["--version"], None).is_none() {
        eprintln!("git is not installed: skipped");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("repo");
    std::fs::create_dir(&root).unwrap();
    git(&root, &["init", "-q"], None).unwrap();
    let mut tree = IgnoreTree::new();
    for (dir, text) in IGNORE_FILES {
        let folder = root.join(dir);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(GITIGNORE_FILE), text).unwrap();
        let (rules, issues) = IgnoreRules::parse(text);
        assert!(issues.is_empty(), "{dir}: {issues:?}");
        tree.add(dir, GITIGNORE_FILE, rules);
    }
    for file in FILES {
        let path = root.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"x").unwrap();
    }

    // Every path, one by one: `git check-ignore` prints the ignored ones.
    let dirs = dirs_of(FILES);
    let mut paths: Vec<(String, bool)> = FILES.iter().map(|f| ((*f).to_owned(), false)).collect();
    paths.extend(dirs.iter().map(|d| (d.clone(), true)));
    let input: String = paths.iter().map(|(p, _)| format!("{p}\n")).collect();
    let out = git(&root, &["check-ignore", "--stdin"], Some(&input)).unwrap();
    let by_git: BTreeSet<String> = out.lines().map(str::to_owned).collect();
    let by_arka: BTreeSet<String> = paths
        .iter()
        .filter(|(p, is_dir)| tree.is_path_ignored(p, *is_dir))
        .map(|(p, _)| p.clone())
        .collect();
    pretty_assertions::assert_eq!(by_arka, by_git);
    assert!(!by_git.is_empty() && by_git.len() < paths.len());

    // What is left to copy: `git ls-files --others` (which never descends into an excluded
    // directory either).
    let out = git(&root, &["ls-files", "--others", "--exclude-standard"], None).unwrap();
    let kept_by_git: BTreeSet<String> = out
        .lines()
        .filter(|l| !l.ends_with(GITIGNORE_FILE))
        .map(str::to_owned)
        .collect();
    let kept_by_arka: BTreeSet<String> = FILES
        .iter()
        .filter(|f| !tree.is_path_ignored(f, false))
        .map(|f| (*f).to_owned())
        .collect();
    pretty_assertions::assert_eq!(kept_by_arka, kept_by_git);
}
