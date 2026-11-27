//! Where a detection looks for repositories (SDD §6.14): the roots of the file tasks of the
//! server and the usual places of web apps, at most [`DETECTION_DEPTH`] levels down.

use super::repository::is_within;
use crate::tasks::RemotePath;

/// How many levels below each root a detection goes.
pub const DETECTION_DEPTH: u8 = 4;

/// Usual places of the working trees of a server (`~` is added by the reader: it is the
/// login folder of the access).
pub const TYPICAL_ROOTS: [&str; 3] = ["/var/www", "/srv", "/home"];

/// The roots of a detection: the roots of the file tasks first, then the typical ones, without
/// duplicates nor roots inside another root of the list (they are walked anyway). The root
/// `/` of a task is skipped: walking a whole server is never what the user meant.
#[must_use]
pub fn detection_roots(task_roots: &[RemotePath]) -> Vec<RemotePath> {
    let mut candidates: Vec<RemotePath> = task_roots
        .iter()
        .filter(|r| !r.is_root())
        .cloned()
        .collect();
    candidates.extend(TYPICAL_ROOTS.iter().filter_map(|r| RemotePath::new(r).ok()));
    let mut roots: Vec<RemotePath> = Vec::new();
    for candidate in candidates {
        if roots.iter().any(|r| is_within(&candidate, r)) {
            continue;
        }
        roots.retain(|r| !is_within(r, &candidate));
        roots.push(candidate);
    }
    roots
}

/// The working tree of a `.git` folder found by a detection (`/srv/app/.git` → `/srv/app`).
#[must_use]
pub fn work_tree_of(git_dir: &RemotePath) -> Option<RemotePath> {
    let parent = git_dir.as_str().strip_suffix("/.git")?;
    RemotePath::new(if parent.is_empty() { "/" } else { parent }).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> RemotePath {
        RemotePath::new(s).unwrap()
    }

    #[test]
    fn roots_are_deduplicated_and_nested_ones_dropped() {
        let roots = detection_roots(&[p("/var/www/shop"), p("/"), p("/opt/app"), p("/srv")]);
        let names: Vec<_> = roots.iter().map(RemotePath::as_str).collect();
        assert_eq!(names, ["/opt/app", "/srv", "/var/www", "/home"]);
    }

    #[test]
    fn the_work_tree_is_the_parent_of_git() {
        assert_eq!(work_tree_of(&p("/srv/app/.git")), Some(p("/srv/app")));
        assert_eq!(work_tree_of(&p("/.git")), Some(p("/")));
        assert_eq!(work_tree_of(&p("/srv/app")), None);
    }
}
