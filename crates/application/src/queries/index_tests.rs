//! The queries over the index of the versions with the in-memory index.

use arka_time::SignedDuration;
use futures::executor::block_on;

use super::{
    CompareVersions, ExportVersionReport, GetVersionContents, GetVersionReport, ListVersionFiles,
    SearchFiles,
};
use crate::dto::{FileChangeDto, IndexFileStatusDto};
use crate::ports::{IndexFile, IndexFileKind, IndexFileStatus, IndexMeta, IndexTable, PageRequest};
use crate::testing::{IndexData, TestEnv, sftp_access, version_dto};

fn file(path: &str, sha: &str, size: u64) -> IndexFile {
    IndexFile {
        size,
        sha256: Some(sha.repeat(64 / sha.len())),
        mode: Some(0o644),
        owner: Some("www-data".into()),
        mtime: Some(arka_time::from_unix(1_764_000_000, 0).unwrap()),
        ..IndexFile::new(path, IndexFileKind::File, IndexFileStatus::Stored)
    }
}

fn data(files: Vec<IndexFile>) -> IndexData {
    IndexData {
        files,
        finished: true,
        meta: IndexMeta {
            tables: vec![IndexTable {
                name: "orders".into(),
                kind: "table".into(),
                rows: Some(3),
                ..IndexTable::default()
            }],
            ..IndexMeta::default()
        },
    }
}

struct World {
    env: TestEnv,
    a: arka_domain::catalog::BackupVersion,
    b: arka_domain::catalog::BackupVersion,
    old: arka_domain::catalog::BackupVersion,
}

fn world() -> World {
    let env = TestEnv::new();
    let server = env.seed_server("web-01", vec![sftp_access(None)]);
    let plan = env.seed_files_plan(&server, "/var/www");
    let now = env.clock.now();
    let old = env.seed_version(&plan, now - SignedDuration::from_hours(72), 10);
    let a = env.seed_version(&plan, now - SignedDuration::from_hours(48), 10);
    let b = env.seed_version(&plan, now - SignedDuration::from_hours(24), 10);
    let index = &env.restore.index;
    index.insert(
        a.file(),
        data(vec![
            IndexFile::new("src", IndexFileKind::Dir, IndexFileStatus::Stored),
            file("config.php", "a", 10),
            file("src/a.php", "b", 5),
            IndexFile::new("gone.log", IndexFileKind::File, IndexFileStatus::Vanished),
        ]),
    );
    index.insert(
        b.file(),
        data(vec![
            file("config.php", "c", 10),
            file("new.txt", "d", 4),
            IndexFile::new("src", IndexFileKind::Dir, IndexFileStatus::Stored),
        ]),
    );
    // The registry (search goes through it): newest first.
    let mut rows = Vec::new();
    for v in [&b, &a, &old] {
        let mut dto = version_dto(plan.id(), v.file().as_str());
        dto.id = v.id().to_string();
        dto.created_at = crate::dto::timestamp(v.created_at());
        rows.push(dto);
    }
    env.catalog.set(rows);
    World { env, a, b, old }
}

#[test]
fn the_report_and_the_tree_come_from_the_index() {
    let w = world();
    let q = w.env.restore_queries();
    let report = block_on(q.ask(GetVersionReport {
        version_id: w.a.id().to_string(),
    }))
    .unwrap();
    assert!(report.has_index);
    let tree = report.tree.unwrap();
    assert_eq!((tree.files, tree.directories), (2, 1));
    assert_eq!(report.tables[0].rows, Some(3));
    let files = block_on(q.ask(ListVersionFiles {
        version_id: w.a.id().to_string(),
        dir: None,
    }))
    .unwrap();
    let names: Vec<(&str, bool)> = files
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.is_dir))
        .collect();
    assert_eq!(
        names,
        vec![("src", true), ("config.php", false), ("gone.log", false)]
    );
    assert_eq!(
        files.entries[2].file.as_ref().unwrap().status,
        IndexFileStatusDto::Vanished
    );
    // The restore tree only has what is in the zip.
    let contents = block_on(q.ask(GetVersionContents {
        version_id: w.a.id().to_string(),
        dir: None,
    }))
    .unwrap();
    let names: Vec<&str> = contents.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, vec!["src", "config.php"]);
    assert_eq!((contents.total_files, contents.total_bytes), (2, 15));
    assert!(contents.entries[1].modified_at.is_some());
}

#[test]
fn versions_without_index_get_only_the_summary() {
    let w = world();
    let q = w.env.restore_queries();
    let report = block_on(q.ask(GetVersionReport {
        version_id: w.old.id().to_string(),
    }))
    .unwrap();
    assert!(!report.has_index);
    assert_eq!(report.summary.version_id, w.old.id().to_string());
    assert!(report.phases.is_empty() && report.tree.is_none());
    let html = block_on(q.ask(ExportVersionReport {
        version_id: w.old.id().to_string(),
    }))
    .unwrap();
    assert!(html.html.contains("anterior al índice"));
}

#[test]
fn search_groups_by_version_and_marks_the_changes() {
    let w = world();
    w.env.restore.index.drop_sidecar(w.old.file());
    let q = w.env.restore_queries();
    let found = block_on(q.ask(SearchFiles {
        glob: Some("config.php".into()),
        ..SearchFiles::default()
    }))
    .unwrap();
    assert_eq!(found.versions_scanned, 3);
    assert_eq!(found.versions_without_index, 1);
    assert_eq!(found.total_matches, 2);
    assert_eq!(
        found.groups[0].version_id,
        w.b.id().to_string(),
        "newest first"
    );
    assert!(found.groups[0].matches[0].changed);
    assert_eq!(found.timelines[0].changes, 1);
    // The limit truncates.
    let limited = block_on(q.ask(SearchFiles {
        query: Some("p".into()),
        limit: Some(1),
        ..SearchFiles::default()
    }))
    .unwrap();
    assert_eq!(limited.total_matches, 1);
    assert!(limited.truncated);
}

#[test]
fn compare_orders_the_versions_and_pages_the_files() {
    let w = world();
    let q = w.env.restore_queries();
    let c = block_on(q.ask(CompareVersions {
        a: w.b.id().to_string(),
        b: w.a.id().to_string(),
        change: None,
        page: PageRequest::first(2),
    }))
    .unwrap();
    assert!(c.comparable);
    assert_eq!(c.a.version_id, w.a.id().to_string());
    assert_eq!((c.added, c.removed, c.modified), (1, 1, 1));
    assert_eq!(c.files.total, 3);
    assert_eq!(c.files.items.len(), 2);
    assert_eq!(c.files.items[0].change, FileChangeDto::Modified);
    // With a version without index there is nothing to compare.
    let none = block_on(q.ask(CompareVersions {
        a: w.old.id().to_string(),
        b: w.a.id().to_string(),
        change: Some(FileChangeDto::Added),
        page: PageRequest::first(10),
    }))
    .unwrap();
    assert!(!none.comparable);
    assert!(!none.a.has_index && none.b.has_index);
    assert!(
        block_on(q.ask(CompareVersions {
            a: w.a.id().to_string(),
            b: w.a.id().to_string(),
            change: None,
            page: PageRequest::first(10),
        }))
        .is_err(),
        "two different versions"
    );
}

#[test]
fn the_exported_report_is_self_contained() {
    let w = world();
    let html = block_on(w.env.restore_queries().ask(ExportVersionReport {
        version_id: w.a.id().to_string(),
    }))
    .unwrap();
    assert!(html.html.starts_with("<!DOCTYPE html>"));
    assert!(html.html.contains("src/a.php") && html.html.contains("rw-r--r--"));
    assert!(html.html.contains("prefers-color-scheme"));
    assert!(!html.html.contains("<script") && !html.html.contains("http"));
    assert!(html.file_name.ends_with(".html"));
}
