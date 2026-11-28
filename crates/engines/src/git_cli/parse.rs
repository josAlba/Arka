//! Parsers of the machine formats `git` prints (`-z`, porcelain v2, `%x1f` separators).

use super::model::{
    ChangeKind, ChangedFile, CommitDetails, GitRef, GraphCommit, MAX_STATUS_ENTRIES, RefKind,
    StatusEntry, StatusSnapshot,
};
use crate::common::{EngineError, Result};

const UNIT: char = '\u{1f}';

fn bad(what: &str) -> EngineError {
    EngineError::Protocol(format!("git: unexpected {what}"))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// `git version 2.43.0` / `git version 2.39.3 (Apple Git-145)` → `2.39.3`.
#[must_use]
pub fn parse_version(out: &str) -> Option<String> {
    let rest = out.trim().strip_prefix("git version ")?;
    let version = rest.split_whitespace().next()?;
    version
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_digit())
        .then(|| version.to_owned())
}

/// `git status --porcelain=v2 --branch -z`.
pub fn parse_status(out: &[u8]) -> Result<StatusSnapshot> {
    let mut status = StatusSnapshot::default();
    let mut records = out.split(|b| *b == 0).filter(|r| !r.is_empty());
    while let Some(record) = records.next() {
        let line = text(record);
        if let Some(header) = line.strip_prefix("# ") {
            let (key, value) = header.split_once(' ').unwrap_or((header, ""));
            match key {
                "branch.oid" if value != "(initial)" => status.head = Some(value.to_owned()),
                "branch.head" if value != "(detached)" => status.branch = Some(value.to_owned()),
                "branch.upstream" => status.upstream = Some(value.to_owned()),
                "branch.ab" => {
                    for part in value.split_whitespace() {
                        if let Some(a) = part.strip_prefix('+') {
                            status.ahead = a.parse().unwrap_or(0);
                        } else if let Some(b) = part.strip_prefix('-') {
                            status.behind = b.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let entry = match line.as_bytes().first() {
            Some(b'1') => {
                let fields: Vec<&str> = line.splitn(9, ' ').collect();
                let (xy, path) = (fields.get(1), fields.get(8));
                let (Some(xy), Some(path)) = (xy, path) else {
                    return Err(bad("status entry"));
                };
                tracked(xy, path, None)
            }
            Some(b'2') => {
                let fields: Vec<&str> = line.splitn(10, ' ').collect();
                let (Some(xy), Some(path)) = (fields.get(1), fields.get(9)) else {
                    return Err(bad("status rename"));
                };
                let orig = records.next().map(text);
                tracked(xy, path, orig)
            }
            Some(b'u') => {
                let fields: Vec<&str> = line.splitn(11, ' ').collect();
                let Some(path) = fields.get(10) else {
                    return Err(bad("status conflict"));
                };
                StatusEntry {
                    path: (*path).to_owned(),
                    orig_path: None,
                    change: ChangeKind::Conflicted,
                    staged: false,
                }
            }
            Some(b'?') => StatusEntry {
                path: line.get(2..).unwrap_or_default().to_owned(),
                orig_path: None,
                change: ChangeKind::Untracked,
                staged: false,
            },
            _ => continue,
        };
        if status.entries.len() < MAX_STATUS_ENTRIES {
            status.entries.push(entry);
        } else {
            status.truncated = true;
        }
    }
    Ok(status)
}

fn tracked(xy: &str, path: &str, orig: Option<String>) -> StatusEntry {
    let bytes = xy.as_bytes();
    let (x, y) = (
        bytes.first().copied().unwrap_or(b'.'),
        bytes.get(1).copied().unwrap_or(b'.'),
    );
    let letter = if y == b'.' { x } else { y };
    StatusEntry {
        path: path.to_owned(),
        orig_path: orig,
        change: ChangeKind::from_letter(letter).unwrap_or(ChangeKind::Modified),
        staged: x != b'.',
    }
}

/// `git log -z --format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%s`.
pub fn parse_log(out: &[u8]) -> Result<Vec<GraphCommit>> {
    out.split(|b| *b == 0)
        .map(|r| text(r).trim_start_matches('\n').to_owned())
        .filter(|r| !r.is_empty())
        .map(|record| {
            let f: Vec<&str> = record.splitn(6, UNIT).collect();
            let [id, parents, name, email, at, summary] = f.as_slice() else {
                return Err(bad("log record"));
            };
            Ok(GraphCommit {
                id: (*id).to_owned(),
                parents: parents.split_whitespace().map(str::to_owned).collect(),
                author_name: (*name).to_owned(),
                author_email: (*email).to_owned(),
                authored_at: at.trim().parse().map_err(|_| bad("author date"))?,
                summary: summary.trim_end().to_owned(),
            })
        })
        .collect()
}

/// `git for-each-ref --format=%(refname)%1f%(objectname)%1f%(*objectname)%1f%(upstream:short)`.
#[must_use]
pub fn parse_refs(out: &str) -> Vec<GitRef> {
    out.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split(UNIT).collect();
            let (full, object) = (*f.first()?, *f.get(1)?);
            let peeled = f.get(2).copied().filter(|p| !p.is_empty());
            let upstream = f
                .get(3)
                .copied()
                .filter(|u| !u.is_empty())
                .map(str::to_owned);
            let (kind, name) = if let Some(n) = full.strip_prefix("refs/heads/") {
                (RefKind::Local, n)
            } else if let Some(n) = full.strip_prefix("refs/remotes/") {
                if n.ends_with("/HEAD") {
                    return None;
                }
                (RefKind::Remote, n)
            } else {
                (RefKind::Tag, full.strip_prefix("refs/tags/")?)
            };
            Some(GitRef {
                name: name.to_owned(),
                kind,
                target: peeled.unwrap_or(object).to_owned(),
                upstream,
            })
        })
        .collect()
}

/// `git show -s --format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%B`.
pub fn parse_commit(out: &str) -> Result<CommitDetails> {
    let f: Vec<&str> = out.splitn(9, UNIT).collect();
    let [id, parents, an, ae, at, cn, ce, ct, message] = f.as_slice() else {
        return Err(bad("commit"));
    };
    let time = |raw: &str| raw.trim().parse::<i64>().map_err(|_| bad("commit date"));
    Ok(CommitDetails {
        id: id.trim().to_owned(),
        parents: parents.split_whitespace().map(str::to_owned).collect(),
        author_name: (*an).to_owned(),
        author_email: (*ae).to_owned(),
        authored_at: time(at)?,
        committer_name: (*cn).to_owned(),
        committer_email: (*ce).to_owned(),
        committed_at: time(ct)?,
        message: message.trim_end().to_owned(),
        files: Vec::new(),
    })
}

/// `git diff-tree --name-status -z`: `M\0path\0`, `R100\0old\0new\0`.
#[must_use]
pub fn parse_name_status(out: &[u8]) -> Vec<ChangedFile> {
    let mut fields = out.split(|b| *b == 0).filter(|r| !r.is_empty()).map(text);
    let mut files = Vec::new();
    while let Some(status) = fields.next() {
        let letter = status.as_bytes().first().copied().unwrap_or(b'M');
        let change = ChangeKind::from_letter(letter).unwrap_or(ChangeKind::Modified);
        let Some(first) = fields.next() else { break };
        let (old_path, path) = if matches!(change, ChangeKind::Renamed | ChangeKind::Copied) {
            match fields.next() {
                Some(new) => (Some(first), new),
                None => (None, first),
            }
        } else {
            (None, first)
        };
        files.push(ChangedFile {
            path,
            old_path,
            change,
            additions: None,
            deletions: None,
        });
    }
    files
}

/// `git diff-tree --numstat -z`: `add\tdel\tpath\0`, renames `add\tdel\t\0old\0new\0`,
/// binaries `-\t-\t…`. Returns `(path, additions, deletions)`.
#[must_use]
pub fn parse_numstat(out: &[u8]) -> Vec<(String, Option<u32>, Option<u32>)> {
    let mut fields = out.split(|b| *b == 0).map(text);
    let mut rows = Vec::new();
    while let Some(field) = fields.next() {
        if field.is_empty() {
            continue;
        }
        let mut parts = field.splitn(3, '\t');
        let (Some(add), Some(del)) = (parts.next(), parts.next()) else {
            continue;
        };
        let path = match parts.next() {
            Some(p) if !p.is_empty() => p.to_owned(),
            // A rename: the old and the new path follow.
            _ => {
                let _old = fields.next();
                fields.next().unwrap_or_default()
            }
        };
        rows.push((path, add.parse().ok(), del.parse().ok()));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(
            parse_version("git version 2.43.0\n").as_deref(),
            Some("2.43.0")
        );
        assert_eq!(
            parse_version("git version 2.39.3 (Apple Git-145)").as_deref(),
            Some("2.39.3")
        );
        assert_eq!(parse_version("bash: git: command not found"), None);
    }

    #[test]
    fn status_porcelain_v2() {
        let raw = b"# branch.oid 1234567890abcdef\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -3\0\
1 .M N... 100644 100644 100644 aaa bbb index.php\0\
1 A. N... 000000 100644 100644 000 ccc new file.txt\0\
2 R. N... 100644 100644 100644 ddd eee R100 b.txt\0a.txt\0\
u UU N... 100644 100644 100644 100644 f g h conflict.txt\0\
? tmp/cache.log\0";
        let s = parse_status(raw).unwrap();
        assert_eq!(s.branch.as_deref(), Some("main"));
        assert_eq!(s.head.as_deref(), Some("1234567890abcdef"));
        assert_eq!(s.upstream.as_deref(), Some("origin/main"));
        assert_eq!((s.ahead, s.behind), (2, 3));
        let kinds: Vec<_> = s
            .entries
            .iter()
            .map(|e| (e.path.as_str(), e.change, e.staged))
            .collect();
        assert_eq!(
            kinds,
            [
                ("index.php", ChangeKind::Modified, false),
                ("new file.txt", ChangeKind::Added, true),
                ("b.txt", ChangeKind::Renamed, true),
                ("conflict.txt", ChangeKind::Conflicted, false),
                ("tmp/cache.log", ChangeKind::Untracked, false),
            ]
        );
        assert_eq!(s.entries[2].orig_path.as_deref(), Some("a.txt"));
        let detached = parse_status(b"# branch.oid (initial)\0# branch.head (detached)\0").unwrap();
        assert_eq!(detached.branch, None);
        assert_eq!(detached.head, None);
    }

    #[test]
    fn log_records() {
        let raw = "aaa\u{1f}bbb ccc\u{1f}Ana\u{1f}ana@x.es\u{1f}1700000000\u{1f}Merge branch 'dev'\0\
bbb\u{1f}\u{1f}Luis\u{1f}l@x.es\u{1f}1690000000\u{1f}Initial commit";
        let log = parse_log(raw.as_bytes()).unwrap();
        assert_eq!(log.len(), 2);
        assert_eq!(log[0].parents, ["bbb", "ccc"]);
        assert_eq!(log[1].parents, Vec::<String>::new());
        assert_eq!(log[0].authored_at, 1_700_000_000);
        assert_eq!(log[0].summary, "Merge branch 'dev'");
        assert!(parse_log(b"broken").is_err());
    }

    #[test]
    fn refs_are_classified_and_tags_peeled() {
        let raw = "refs/heads/main\u{1f}aaa\u{1f}\u{1f}origin/main\n\
refs/remotes/origin/HEAD\u{1f}aaa\u{1f}\u{1f}\n\
refs/remotes/origin/main\u{1f}aaa\u{1f}\u{1f}\n\
refs/tags/v1.0\u{1f}tagobj\u{1f}ccc\u{1f}\n\
refs/stash\u{1f}x\u{1f}\u{1f}\n";
        let refs = parse_refs(raw);
        assert_eq!(refs.len(), 3);
        assert_eq!(refs[0].kind, RefKind::Local);
        assert_eq!(refs[0].upstream.as_deref(), Some("origin/main"));
        assert_eq!(refs[1].name, "origin/main");
        assert_eq!(refs[2].target, "ccc");
    }

    #[test]
    fn commits_and_their_files() {
        let raw = "aaa\u{1f}bbb\u{1f}Ana\u{1f}a@x\u{1f}10\u{1f}Luis\u{1f}l@x\u{1f}20\u{1f}Fix login\n\nLong body\n";
        let c = parse_commit(raw).unwrap();
        assert_eq!(c.message, "Fix login\n\nLong body");
        assert_eq!(c.committed_at, 20);
        let names = parse_name_status(b"M\0src/a.php\0R095\0old.txt\0new.txt\0D\0gone\0");
        assert_eq!(names.len(), 3);
        assert_eq!(names[1].old_path.as_deref(), Some("old.txt"));
        assert_eq!(names[1].path, "new.txt");
        let stats = parse_numstat(b"3\t1\tsrc/a.php\0" as &[u8]);
        assert_eq!(stats, [("src/a.php".to_owned(), Some(3), Some(1))]);
        let renamed = parse_numstat(b"0\t0\t\0old.txt\0new.txt\0-\t-\tlogo.png\0");
        assert_eq!(renamed[0].0, "new.txt");
        assert_eq!(renamed[1], ("logo.png".to_owned(), None, None));
    }
}
