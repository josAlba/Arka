//! The frozen test vectors of `docs/format/arka-dedup-1.md` §10 (in `tests/vectors/`).
//! Every implementation of the format must reproduce them; the files are never edited.
//!
//! `cargo test -p arka-dedup --test vectors -- --ignored regenerate` writes the binary
//! vectors **only if they are missing** (they were generated once, with this code, and the
//! chunking vectors were computed independently from the text of the format).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs::{self, File};
use std::io::Cursor;
use std::path::PathBuf;

use arka_dedup::chunker::{Chunker, cut_all};
use arka_dedup::pack::{BlobCompressor, FLAG_ZSTD, PackHeader, PackReader, PackWriter};
use arka_dedup::segment::{Segment, SegmentKind, SegmentPack};
use arka_dedup::tree::{TreeBackup, TreeDedup, TreeFile, TreeReader, TreeWriter, chunker_text};
use arka_dedup::{ChunkId, PackId, hex};
use sha2::{Digest, Sha256};

use common::{VECTOR_REPO_ID, splitmix, vector_key};

fn vectors() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/vectors")
}

fn sha(bytes: &[u8]) -> String {
    hex::encode(&Sha256::digest(bytes))
}

// ---------------------------------------------------------------- keys and chunking (§3, §4)

#[test]
fn keys_and_chunking() {
    let text = fs::read_to_string(vectors().join("chunking.txt")).unwrap();
    let keys = vector_key().derive();
    let inputs = [
        ("A", splitmix(0x0123_4567_89AB_CDEF, 5_255_225)),
        ("B", vec![0u8; 16_777_316]),
    ];
    let mut chunks_checked = 0;
    for line in text
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let f: Vec<&str> = line.split(' ').collect();
        match f[0] {
            "id_key" => assert_eq!(hex::encode(keys.id_key()), f[1]),
            "key_id" => assert_eq!(keys.key_id().to_hex(), f[1]),
            "gear_sha256" => assert_eq!(sha(&keys.gear().to_bytes()), f[1]),
            "G0" => {
                assert_eq!(format!("{:016x}", keys.gear().table()[0]), f[1]);
                assert_eq!(format!("{:016x}", keys.gear().table()[255]), f[3]);
            }
            "input" => {
                let data = &inputs.iter().find(|(n, _)| *n == f[1]).unwrap().1;
                assert_eq!(data.len().to_string(), f[2]);
                assert_eq!(sha(data), f[3]);
            }
            "chunk" => {
                let data = &inputs.iter().find(|(n, _)| *n == f[1]).unwrap().1;
                let (offset, len): (usize, usize) = (f[2].parse().unwrap(), f[3].parse().unwrap());
                assert_eq!(keys.chunk_id(&data[offset..offset + len]).to_hex(), f[4]);
                chunks_checked += 1;
            }
            other => panic!("unknown vector line {other}"),
        }
    }
    assert_eq!(chunks_checked, 8);
    // The cuts themselves, whole and streamed with an odd read size.
    for (name, data) in &inputs {
        let expected: Vec<usize> = text
            .lines()
            .filter(|l| l.starts_with(&format!("chunk {name} ")))
            .map(|l| l.split(' ').nth(3).unwrap().parse().unwrap())
            .collect();
        assert_eq!(cut_all(keys.gear(), data), expected, "input {name}");
        assert_eq!(common::stream_cuts(keys.gear(), data, 77_777), expected);
        let mut chunker = Chunker::new();
        let file = arka_dedup::chunker::chunk_file::<_, std::io::Error>(
            &mut chunker,
            &keys,
            &data[..],
            |_| Ok(()),
        )
        .unwrap();
        assert_eq!(hex::encode(&file.sha256), sha(data));
        assert_eq!(file.chunks.len(), expected.len());
    }
}

// ---------------------------------------------------------------- pack and segment (§5, §6)

fn pack_chunks() -> [Vec<u8>; 2] {
    [
        b"Arka ".iter().copied().cycle().take(10_000).collect(),
        splitmix(0xFEED_FACE_CAFE_BEEF, 3_000),
    ]
}

fn write_vector_pack() -> Vec<u8> {
    let keys = vector_key().derive();
    let mut c = BlobCompressor::new().unwrap();
    let header = PackHeader {
        key_id: keys.key_id(),
        repo_id: VECTOR_REPO_ID,
    };
    let mut w = PackWriter::new(Vec::new(), header).unwrap();
    for d in pack_chunks() {
        w.add(&mut c, keys.chunk_id(&d), &d).unwrap();
    }
    w.finish().unwrap().0
}

fn vector_segment(pack: &[u8]) -> Segment {
    let r = PackReader::open(Cursor::new(pack)).unwrap();
    Segment {
        repo_id: VECTOR_REPO_ID,
        kind: SegmentKind::Write,
        created_at: 1_764_558_900,
        packs: vec![SegmentPack {
            pack_id: PackId(Sha256::digest(pack).into()),
            stored_size: pack.len() as u64,
            key_id: r.header().key_id,
            entries: r.entries().to_vec(),
        }],
    }
}

#[test]
fn pack_vector() {
    let keys = vector_key().derive();
    let frozen = fs::read(vectors().join("pack-1.pack")).unwrap();
    assert_eq!(
        sha(&frozen),
        "9cac8df62f1eb7f9abdb3d6b4ac9a457bc1e532424d4c8b1275927256d31437b",
        "pack-1.pack changed"
    );
    let mut r = PackReader::open(Cursor::new(&frozen[..])).unwrap();
    assert_eq!(r.header().key_id, keys.key_id());
    assert_eq!(r.header().repo_id, VECTOR_REPO_ID);
    let chunks = pack_chunks();
    assert_eq!(r.entries().len(), 2);
    assert!(r.entries()[0].flags & FLAG_ZSTD != 0);
    assert_eq!(r.entries()[1].flags, 0);
    for (i, d) in chunks.iter().enumerate() {
        assert_eq!(r.entries()[i].id, keys.chunk_id(d));
        assert_eq!(&r.read_chunk(i, Some(&keys)).unwrap(), d);
    }

    // The writer gives the same layout: header, raw blob and table byte for byte (the zstd
    // frame may differ between zstd versions; any valid frame is accepted by readers).
    let written = write_vector_pack();
    let w = PackReader::open(Cursor::new(&written[..])).unwrap();
    let zstd_end = r.entries()[0].end() as usize;
    if written.len() == frozen.len() {
        assert_eq!(written[..36], frozen[..36]);
        assert_eq!(written[zstd_end..], frozen[zstd_end..]);
    }
    assert_eq!(w.entries()[0].id, r.entries()[0].id);
    assert_eq!(w.entries()[1].stored_len, r.entries()[1].stored_len);
}

#[test]
fn segment_vector() {
    let pack = fs::read(vectors().join("pack-1.pack")).unwrap();
    let frozen = fs::read(vectors().join("segment-1.idx")).unwrap();
    assert_eq!(
        sha(&frozen),
        "b8572596e988c3fd0b25f54a83d9b75e5255bfa99be5b18b8656677583213705",
        "segment-1.idx changed"
    );
    let expected = vector_segment(&pack);
    assert_eq!(Segment::decode(&frozen).unwrap(), expected);
    assert_eq!(
        expected.encode().unwrap(),
        frozen,
        "the writer must be byte-exact"
    );
}

// ---------------------------------------------------------------- tree (§7)

fn tree_rows() -> (TreeBackup, Vec<TreeFile>, TreeDedup) {
    let keys = vector_key().derive();
    let chunks = pack_chunks();
    let ids: Vec<ChunkId> = chunks.iter().map(|d| keys.chunk_id(d)).collect();
    let whole: Vec<u8> = chunks.concat();
    let backup = TreeBackup {
        version_id: "01937a2e-6000-7000-8000-000000000001".into(),
        run_id: "01937a2e-6000-7000-8000-000000000002".into(),
        created_at: Some(1_764_558_900),
        finished_at: Some(1_764_558_960),
        kind: "files".into(),
        format_version: 3,
        original_bytes: Some(whole.len() as i64),
        ..TreeBackup::default()
    };
    let files = vec![
        TreeFile {
            path: "a.txt".into(),
            kind: "file".into(),
            size: whole.len() as i64,
            mode: Some(0o644),
            mtime: Some(1_764_000_000),
            sha256: Some(sha(&whole)),
            status: "stored".into(),
            chunks: Some(ids.clone()),
            ..TreeFile::default()
        },
        TreeFile {
            path: "b/c.bin".into(),
            kind: "file".into(),
            size: chunks[1].len() as i64,
            mode: Some(0o600),
            mtime: Some(1_764_000_001),
            sha256: Some(sha(&chunks[1])),
            status: "stored".into(),
            chunks: Some(vec![ids[1]]),
            ..TreeFile::default()
        },
    ];
    let dedup = TreeDedup {
        repo_id: "01937a2e-5c1f-7c3e-9a10-2b6f0d8e4c11".into(),
        key_id: keys.key_id().to_hex(),
        parent_version: None,
        chunker: chunker_text(),
        chunks_total: 3,
        chunks_new: 2,
        logical_bytes: (whole.len() + chunks[1].len()) as i64,
        new_raw_bytes: whole.len() as i64,
        new_stored_bytes: 3_100,
        files_read: 2,
        files_reused: 0,
    };
    (backup, files, dedup)
}

#[test]
fn tree_vector() {
    let dir = tempfile::tempdir().unwrap();
    let frozen = vectors().join("tree-1.tree.zst");
    let r = TreeReader::open(File::open(&frozen).unwrap(), &dir.path().join("t.sqlite")).unwrap();
    let (backup, files, dedup) = tree_rows();
    assert_eq!(r.backup().unwrap().unwrap(), backup);
    assert_eq!(r.dedup().unwrap().unwrap(), dedup);
    let mut back = Vec::new();
    r.for_each_file(|f| {
        back.push(f);
        Ok(())
    })
    .unwrap();
    assert_eq!(back, files);

    // Restoring `a.txt` from the vector pack gives back its bytes and its SHA-256 (§8).
    let pack = fs::read(vectors().join("pack-1.pack")).unwrap();
    let segment = Segment::decode(&fs::read(vectors().join("segment-1.idx")).unwrap()).unwrap();
    let mut reader = PackReader::open(Cursor::new(&pack[..])).unwrap();
    let mut restored = Vec::new();
    for id in files[0].chunks.as_ref().unwrap() {
        let i = segment.packs[0]
            .entries
            .iter()
            .position(|e| e.id == *id)
            .unwrap();
        restored.extend(reader.read_chunk(i, Some(&vector_key().derive())).unwrap());
    }
    assert_eq!(Some(sha(&restored)), files[0].sha256);
}

#[test]
#[ignore = "writes the binary vectors when they are missing"]
fn regenerate() {
    let dir = vectors();
    let pack_path = dir.join("pack-1.pack");
    if !pack_path.exists() {
        fs::write(&pack_path, write_vector_pack()).unwrap();
    }
    let pack = fs::read(&pack_path).unwrap();
    let seg_path = dir.join("segment-1.idx");
    if !seg_path.exists() {
        fs::write(&seg_path, vector_segment(&pack).encode().unwrap()).unwrap();
    }
    let tree_path = dir.join("tree-1.tree.zst");
    if !tree_path.exists() {
        let tmp = tempfile::tempdir().unwrap();
        let (backup, files, dedup) = tree_rows();
        let w = TreeWriter::create(&tmp.path().join("t.sqlite")).unwrap();
        w.set_backup(&backup).unwrap();
        for f in &files {
            w.add_file(f).unwrap();
        }
        w.set_dedup(&dedup).unwrap();
        w.seal(&tree_path).unwrap();
    }
    for name in ["pack-1.pack", "segment-1.idx", "tree-1.tree.zst"] {
        let bytes = fs::read(dir.join(name)).unwrap();
        println!("{name} {} {}", bytes.len(), sha(&bytes));
    }
}
