//! Version trees (format §7): round trip and rejection of what is not a tree.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs::{self, File};

use arka_dedup::tree::{
    TreeBackup, TreeDedup, TreeFile, TreeReader, TreeWriter, USER_VERSION, chunker_text,
};
use arka_dedup::{ChunkId, DedupError};
use sha2::{Digest, Sha256};

pub fn sample_rows() -> (TreeBackup, Vec<TreeFile>, TreeDedup) {
    let backup = TreeBackup {
        version_id: "01937a2e-0000-7000-8000-000000000001".into(),
        run_id: "01937a2e-0000-7000-8000-000000000002".into(),
        created_at: Some(1_764_558_900),
        finished_at: Some(1_764_559_000),
        kind: "files".into(),
        trigger: Some("scheduled".into()),
        app_version: Some("0.3.0".into()),
        format_version: USER_VERSION,
        original_bytes: Some(3_000_005),
        stored_bytes: Some(1_200),
        sha256_of_content: Some("ab".repeat(32)),
        ..TreeBackup::default()
    };
    let files = vec![
        TreeFile {
            path: "docs".into(),
            kind: "dir".into(),
            mode: Some(0o755),
            status: "stored".into(),
            ..TreeFile::default()
        },
        TreeFile {
            path: "docs/a.pdf".into(),
            kind: "file".into(),
            size: 3_000_000,
            mode: Some(0o644),
            mtime: Some(1_700_000_000),
            sha256: Some("cd".repeat(32)),
            status: "stored".into(),
            chunks: Some(vec![ChunkId([1; 32]), ChunkId([2; 32]), ChunkId([1; 32])]),
            inode: Some(42),
            dev: Some(7),
            reused: true,
            ..TreeFile::default()
        },
        TreeFile {
            path: "empty.txt".into(),
            kind: "file".into(),
            sha256: Some("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into()),
            status: "stored".into(),
            chunks: Some(vec![]),
            ..TreeFile::default()
        },
        TreeFile {
            path: "link".into(),
            kind: "symlink".into(),
            symlink_target: Some("docs".into()),
            status: "skipped".into(),
            ..TreeFile::default()
        },
        TreeFile {
            path: "ñandú/ü.txt".into(),
            kind: "file".into(),
            size: 5,
            sha256: Some("ef".repeat(32)),
            status: "stored".into(),
            chunks: Some(vec![ChunkId([3; 32])]),
            ..TreeFile::default()
        },
    ];
    let dedup = TreeDedup {
        repo_id: "01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11".into(),
        key_id: "32536346461b1e24".into(),
        parent_version: Some("2026-11-25_031500".into()),
        chunker: chunker_text(),
        chunks_total: 4,
        chunks_new: 1,
        logical_bytes: 3_000_005,
        new_raw_bytes: 5,
        new_stored_bytes: 5,
        files_read: 1,
        files_reused: 1,
    };
    (backup, files, dedup)
}

#[test]
fn round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let (backup, files, dedup) = sample_rows();
    let w = TreeWriter::create(&dir.path().join("t.sqlite")).unwrap();
    w.set_backup(&backup).unwrap();
    for f in &files {
        w.add_file(f).unwrap();
    }
    w.set_dedup(&dedup).unwrap();
    w.connection()
        .execute(
            "INSERT INTO log (at, level, message) VALUES (1, 'INFO', 'hola')",
            [],
        )
        .unwrap();
    let out = dir.path().join("v.tree.zst");
    let sealed = w.seal(&out).unwrap();
    assert!(
        !dir.path().join("t.sqlite").exists(),
        "the SQLite file is removed"
    );
    let bytes = fs::read(&out).unwrap();
    assert_eq!(sealed.size, bytes.len() as u64);
    assert_eq!(sealed.sha256.as_slice(), Sha256::digest(&bytes).as_slice());
    // One zstd frame with its checksum.
    assert_eq!(
        zstd::zstd_safe::find_frame_compressed_size(&bytes).unwrap(),
        bytes.len()
    );
    assert!(bytes[4] & 0x04 != 0);

    let scratch = dir.path().join("read.sqlite");
    let r = TreeReader::open(File::open(&out).unwrap(), &scratch).unwrap();
    assert_eq!(r.backup().unwrap().unwrap(), backup);
    assert_eq!(r.dedup().unwrap().unwrap(), dedup);
    let mut back = Vec::new();
    r.for_each_file(|f| {
        back.push(f);
        Ok(())
    })
    .unwrap();
    let mut expected = files.clone();
    expected.sort_by(|a, b| a.path.cmp(&b.path));
    assert_eq!(back, expected);
    assert_eq!(r.file("docs/a.pdf").unwrap().unwrap(), files[1]);
    assert_eq!(r.file("nope").unwrap(), None);
    let mut ids = Vec::new();
    r.for_each_chunk(|id| ids.push(id)).unwrap();
    assert_eq!(ids.len(), 4);
    let format: String = r
        .connection()
        .query_row("SELECT format FROM backup", [], |row| row.get(0))
        .unwrap();
    assert_eq!(format, "dedup");
    assert!(
        r.connection().execute("DELETE FROM files", []).is_err(),
        "read-only"
    );
    drop(r);
    assert!(!scratch.exists(), "the scratch file is removed");
}

#[test]
fn what_is_not_a_tree_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let scratch = dir.path().join("s.sqlite");
    // Not zstd.
    assert!(matches!(
        TreeReader::open(&b"hello"[..], &scratch),
        Err(DedupError::Corrupt { .. })
    ));
    assert!(!scratch.exists());
    // zstd, but not SQLite.
    let z = zstd::bulk::compress(&[7u8; 9000], 3).unwrap();
    assert!(TreeReader::open(&z[..], &scratch).is_err());
    assert!(!scratch.exists());
    // A SQLite file that is a version index of format 2.
    let db = dir.path().join("v2.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch(
        "PRAGMA application_id = 1095912257; PRAGMA user_version = 2; CREATE TABLE t (a);",
    )
    .unwrap();
    drop(conn);
    let z = zstd::bulk::compress(&fs::read(&db).unwrap(), 3).unwrap();
    assert!(matches!(
        TreeReader::open(&z[..], &scratch),
        Err(DedupError::Unsupported { .. })
    ));
    // A SQLite file of another application.
    let db = dir.path().join("other.sqlite");
    let conn = rusqlite::Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA user_version = 3; CREATE TABLE t (a);")
        .unwrap();
    drop(conn);
    let z = zstd::bulk::compress(&fs::read(&db).unwrap(), 3).unwrap();
    assert!(matches!(
        TreeReader::open(&z[..], &scratch),
        Err(DedupError::Corrupt { .. })
    ));
    assert!(!scratch.exists());
}

#[test]
fn a_tree_is_never_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path().join("t.sqlite");
    fs::write(&p, b"x").unwrap();
    assert!(TreeWriter::create(&p).is_err());
}
