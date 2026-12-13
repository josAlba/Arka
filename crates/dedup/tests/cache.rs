//! The local index cache: confirmation per segment and reference counts.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use arka_dedup::cache::IndexCache;
use arka_dedup::pack::{HEADER_LEN, PackEntry};
use arka_dedup::segment::{Segment, SegmentKind, SegmentPack};
use arka_dedup::{ChunkId, DedupError, KeyId, PackId};

use common::VECTOR_REPO_ID;

const KEY: KeyId = KeyId([9; 8]);

fn entries(ids: &[u8], len: u32) -> Vec<PackEntry> {
    ids.iter()
        .enumerate()
        .map(|(i, &b)| PackEntry {
            id: ChunkId([b; 32]),
            kind: 1,
            flags: 0,
            offset: HEADER_LEN as u32 + i as u32 * len,
            stored_len: len,
            raw_len: len,
        })
        .collect()
}

fn seg(packs: &[(u8, &[u8])]) -> Segment {
    Segment {
        repo_id: VECTOR_REPO_ID,
        kind: SegmentKind::Write,
        created_at: 0,
        packs: packs
            .iter()
            .map(|&(p, ids)| SegmentPack {
                pack_id: PackId([p; 32]),
                stored_size: 1000,
                key_id: KEY,
                entries: entries(ids, 100),
            })
            .collect(),
    }
}

fn id(b: u8) -> ChunkId {
    ChunkId([b; 32])
}

#[test]
fn a_partial_listing_does_not_forget_a_segment() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    let mut c = IndexCache::open(&path, VECTOR_REPO_ID).unwrap();
    c.apply_segment("s1.idx", &seg(&[(1, &[10])])).unwrap();
    c.apply_segment("s2.idx", &seg(&[(2, &[11])])).unwrap();

    // A first listing that omits `s2.idx` (a truncating server): marked, not forgotten.
    let (once, twice) = c
        .reconcile_listing(&["s1.idx".to_owned()], &["s2.idx".to_owned()])
        .unwrap();
    assert_eq!(once, vec!["s2.idx".to_owned()]);
    assert!(twice.is_empty());
    assert!(c.contains(&id(11)).unwrap(), "still confirmed");
    assert_eq!(c.segments().unwrap().len(), 2);

    // A full listing shows it again: the mark goes away.
    let (once, twice) = c
        .reconcile_listing(&["s1.idx".to_owned(), "s2.idx".to_owned()], &[])
        .unwrap();
    assert!(once.is_empty() && twice.is_empty());
    assert!(c.contains(&id(11)).unwrap());

    // Two partial listings in a row: the second one forgets it.
    c.reconcile_listing(&["s1.idx".to_owned()], &["s2.idx".to_owned()])
        .unwrap();
    let (once, twice) = c
        .reconcile_listing(&["s1.idx".to_owned()], &["s2.idx".to_owned()])
        .unwrap();
    assert!(once.is_empty());
    assert_eq!(twice, vec!["s2.idx".to_owned()]);
}

#[test]
fn unconfirmed_packs_are_invisible_and_dropped_on_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    let mut c = IndexCache::open(&path, VECTOR_REPO_ID).unwrap();
    c.record_pack(&PackId([1; 32]), 1000, &KEY, &entries(&[10, 11], 100))
        .unwrap();
    c.record_pack(&PackId([2; 32]), 1000, &KEY, &entries(&[12], 100))
        .unwrap();
    assert!(!c.contains(&id(10)).unwrap(), "not confirmed yet");
    assert_eq!(c.unconfirmed_packs().unwrap().len(), 2);

    // The segment of pack 1 reaches the destination; the run is cut before pack 2's.
    c.apply_segment("s1.idx", &seg(&[(1, &[10, 11])])).unwrap();
    assert!(c.contains(&id(10)).unwrap());
    let loc = c.locate(&id(11)).unwrap().unwrap();
    assert_eq!(
        (loc.pack_id, loc.key_id, loc.offset),
        (PackId([1; 32]), KEY, 136)
    );
    assert_eq!(c.unconfirmed_packs().unwrap(), vec![PackId([2; 32])]);
    drop(c);

    let c = IndexCache::open(&path, VECTOR_REPO_ID).unwrap();
    assert!(c.unconfirmed_packs().unwrap().is_empty());
    assert!(!c.contains(&id(12)).unwrap());
    assert!(!c.is_lost(&id(12)).unwrap(), "forgotten, not lost");
    assert!(c.contains(&id(10)).unwrap());
    assert_eq!(c.segments().unwrap(), vec!["s1.idx".to_string()]);
}

#[test]
fn another_repository_is_a_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    drop(IndexCache::open(&path, VECTOR_REPO_ID).unwrap());
    assert!(matches!(
        IndexCache::open(&path, [0; 16]),
        Err(DedupError::CacheMismatch)
    ));
}

#[test]
fn reference_counts_and_space() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = IndexCache::open(&dir.path().join("i.sqlite"), VECTOR_REPO_ID).unwrap();
    c.apply_segment("s1.idx", &seg(&[(1, &[1, 2, 3]), (2, &[4])]))
        .unwrap();
    // Applying twice changes nothing.
    c.apply_segment("s1.idx", &seg(&[(1, &[1, 2, 3]), (2, &[4])]))
        .unwrap();

    assert!(
        c.add_tree("a/t1", Some("plan-a"), [id(1), id(2), id(1)])
            .unwrap()
    );
    assert!(
        !c.add_tree("a/t1", Some("plan-a"), [id(1)]).unwrap(),
        "counted once"
    );
    assert!(c.add_tree("b/t2", Some("plan-b"), [id(2), id(4)]).unwrap());
    assert_eq!(c.refcount(&id(1)).unwrap(), 1);
    assert_eq!(c.refcount(&id(2)).unwrap(), 2);
    assert_eq!(c.refcount(&id(3)).unwrap(), 0);

    let s = c.stats().unwrap();
    assert_eq!(
        (s.packs, s.physical_bytes, s.chunks, s.trees),
        (2, 2000, 4, 2)
    );
    assert_eq!(s.referenced_bytes, 300);
    assert_eq!(s.garbage_bytes, 100);

    let usage = c.pack_usage().unwrap();
    assert_eq!(usage[0].pack_id, PackId([1; 32]));
    assert_eq!((usage[0].blob_bytes, usage[0].live_bytes), (300, 200));
    assert_eq!((usage[1].blob_bytes, usage[1].live_bytes), (100, 100));

    assert!(c.remove_tree("a/t1", [id(1), id(2)]).unwrap());
    assert!(!c.remove_tree("a/t1", [id(1), id(2)]).unwrap());
    assert_eq!(c.refcount(&id(1)).unwrap(), 0);
    assert_eq!(c.refcount(&id(2)).unwrap(), 1);
    assert!(!c.has_tree("a/t1").unwrap() && c.has_tree("b/t2").unwrap());
    assert_eq!(c.stats().unwrap().garbage_bytes, 200);
}

#[test]
fn duplicates_missing_packs_and_compaction() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = IndexCache::open(&dir.path().join("i.sqlite"), VECTOR_REPO_ID).unwrap();
    c.apply_segment("s1.idx", &seg(&[(1, &[1, 2])])).unwrap();
    c.add_tree("t", None, [id(1), id(2)]).unwrap();

    // A damaged pack: its chunks are lost.
    c.mark_pack_missing(&PackId([1; 32]), true).unwrap();
    assert!(c.is_lost(&id(1)).unwrap());
    assert_eq!(c.locate(&id(1)).unwrap(), None);

    // Repair: chunk 1 is uploaded again in pack 3.
    c.apply_segment("s2.idx", &seg(&[(3, &[1])])).unwrap();
    assert!(!c.is_lost(&id(1)).unwrap());
    assert_eq!(c.locate(&id(1)).unwrap().unwrap().pack_id, PackId([3; 32]));
    assert!(c.is_lost(&id(2)).unwrap());

    // A compaction: consolidated segment with what lives, then the old ones go.
    c.mark_pack_missing(&PackId([1; 32]), false).unwrap();
    let mut consolidated = seg(&[(3, &[1]), (1, &[1, 2])]);
    consolidated.kind = SegmentKind::Consolidated;
    c.apply_segment("s3.idx", &consolidated).unwrap();
    c.forget_segment("s1.idx").unwrap();
    c.forget_segment("s2.idx").unwrap();
    assert_eq!(c.segments().unwrap(), vec!["s3.idx".to_string()]);
    assert!(c.contains(&id(1)).unwrap() && c.contains(&id(2)).unwrap());
    // Chunk 1 has two copies: one of them is garbage.
    assert_eq!(c.stats().unwrap().garbage_bytes, 100);
    c.remove_pack(&PackId([3; 32])).unwrap();
    assert_eq!(c.locate(&id(1)).unwrap().unwrap().pack_id, PackId([1; 32]));
    assert_eq!(c.stats().unwrap().garbage_bytes, 0);
}

#[test]
fn trees_remember_their_chunks_and_the_packs_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = IndexCache::open(&dir.path().join("i.sqlite"), VECTOR_REPO_ID).unwrap();
    c.apply_segment("s1.idx", &seg(&[(1, &[1, 2]), (2, &[3])]))
        .unwrap();
    c.record_pack(&PackId([5; 32]), 1000, &KEY, &entries(&[9], 100))
        .unwrap();
    assert!(c.add_tree("a/t1", Some("plan-a"), [id(1), id(2)]).unwrap());
    assert!(c.add_tree("b/t2", None, [id(2)]).unwrap());
    c.set_tree_size("a/t1", 4321).unwrap();
    let trees = c.trees().unwrap();
    assert_eq!(trees.len(), 2);
    assert_eq!((trees[0].name.as_str(), trees[0].size), ("a/t1", 4321));
    assert_eq!(c.tree_chunks("a/t1").unwrap(), vec![id(1), id(2)]);
    assert_eq!(
        c.referenced().unwrap().into_iter().collect::<Vec<_>>(),
        vec![id(1), id(2)]
    );

    // Forgotten without saying which chunks it named.
    assert!(c.forget_tree("a/t1").unwrap());
    assert!(!c.forget_tree("a/t1").unwrap());
    assert_eq!(c.refcount(&id(1)).unwrap(), 0);
    assert_eq!(c.refcount(&id(2)).unwrap(), 1);
    assert!(c.tree_chunks("a/t1").unwrap().is_empty());

    let packs = c.packs().unwrap();
    assert_eq!(packs.len(), 3);
    let p1 = packs.iter().find(|p| p.pack_id == PackId([1; 32])).unwrap();
    assert!(p1.confirmed && !p1.missing);
    assert_eq!(p1.entries.len(), 2);
    let p5 = packs.iter().find(|p| p.pack_id == PackId([5; 32])).unwrap();
    assert!(!p5.confirmed, "recorded, not in a segment yet");

    assert_eq!(c.meta("last_prune_at").unwrap(), None);
    c.set_meta("last_prune_at", "2026-11-29T03:00:00Z").unwrap();
    c.set_meta("last_prune_at", "2026-11-30T03:00:00Z").unwrap();
    assert_eq!(
        c.meta("last_prune_at").unwrap().as_deref(),
        Some("2026-11-30T03:00:00Z")
    );
}

#[test]
fn lost_chunks_and_the_trees_that_name_them() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = IndexCache::open(&dir.path().join("index.sqlite"), VECTOR_REPO_ID).unwrap();
    c.apply_segment("s1.idx", &seg(&[(1, &[10, 11]), (2, &[12, 13])]))
        .unwrap();
    c.add_tree("a.tree.zst", None, [id(10), id(11)]).unwrap();
    c.add_tree("b.tree.zst", None, [id(11), id(12), id(99)])
        .unwrap();
    // 99 is unknown (a segment left out): lost only when the cache has every segment.
    assert!(c.lost_chunks(false).unwrap().is_empty());
    assert_eq!(c.lost_chunks(true).unwrap(), vec![id(99)]);
    assert_eq!(c.tree_lost("a.tree.zst", false).unwrap(), Some(0));
    assert_eq!(c.tree_lost("nope", false).unwrap(), None);

    // Pack 2 is damaged: the tree that uses 12 is damaged, the other one is not.
    c.mark_pack_missing(&PackId([2; 32]), true).unwrap();
    assert_eq!(c.lost_chunks(false).unwrap(), vec![id(12)]);
    assert_eq!(
        c.damaged_trees(false).unwrap(),
        vec![("b.tree.zst".to_owned(), 1)]
    );
    assert_eq!(c.tree_lost("b.tree.zst", true).unwrap(), Some(2));

    // A new pack holds 12 again (the next copy, or a repair): nothing is lost.
    c.apply_segment("s2.idx", &seg(&[(3, &[12])])).unwrap();
    assert!(c.lost_chunks(false).unwrap().is_empty());
    assert!(c.damaged_trees(false).unwrap().is_empty());
}
