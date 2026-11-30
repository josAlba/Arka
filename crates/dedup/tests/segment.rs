//! Index segments (format §6): round trips and corruption.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use arka_dedup::pack::{FLAG_ZSTD, HEADER_LEN, PackEntry};
use arka_dedup::segment::{Segment, SegmentKind, SegmentPack};
use arka_dedup::{ChunkId, DedupError, KeyId, PackId};
use proptest::prelude::*;

use common::VECTOR_REPO_ID;

fn pack(seed: u8, sizes: &[(u32, u32)]) -> SegmentPack {
    let mut offset = HEADER_LEN as u32;
    let entries: Vec<PackEntry> = sizes
        .iter()
        .enumerate()
        .map(|(i, &(stored, raw))| {
            let e = PackEntry {
                id: ChunkId([seed.wrapping_add(i as u8); 32]),
                kind: 1,
                flags: if stored == raw { 0 } else { FLAG_ZSTD },
                offset,
                stored_len: stored,
                raw_len: raw,
            };
            offset += stored;
            e
        })
        .collect();
    SegmentPack {
        pack_id: PackId([seed; 32]),
        stored_size: u64::from(offset) + (entries.len() * 48 + 16) as u64,
        key_id: KeyId([seed; 8]),
        entries,
    }
}

fn segment(packs: Vec<SegmentPack>) -> Segment {
    Segment {
        repo_id: VECTOR_REPO_ID,
        kind: SegmentKind::Consolidated,
        created_at: -5,
        packs,
    }
}

#[test]
fn round_trip() {
    let s = segment(vec![
        pack(1, &[(10, 100), (50, 50)]),
        pack(9, &[]),
        pack(3, &[(7, 7)]),
    ]);
    let bytes = s.encode().unwrap();
    assert_eq!(Segment::decode(&bytes).unwrap(), s);
    let empty = segment(vec![]);
    assert_eq!(Segment::decode(&empty.encode().unwrap()).unwrap(), empty);
}

#[test]
fn inconsistent_tables_are_rejected_even_with_a_valid_checksum() {
    use sha2::{Digest, Sha256};
    let reseal = |mut body: Vec<u8>| {
        body.truncate(body.len() - 32);
        let sum = Sha256::digest(&body);
        body.extend_from_slice(&sum);
        body
    };
    let s = segment(vec![pack(1, &[(10, 100), (50, 50)])]);
    let good = s.encode().unwrap();
    // First entry starts at 44 + 52; its offset field is 36 bytes into it.
    let entry = 44 + 52;
    for (pos, value) in [
        (entry + 36, 99u8),    // offset not right after the header
        (entry + 32, 2),       // unknown kind
        (entry + 33, 0x02),    // unknown flag
        (entry + 34, 1),       // reserved
        (entry + 48 + 40, 49), // a gap between two blobs
        (24, 7),               // unknown segment kind
        (26, 1),               // reserved header byte
    ] {
        let mut bad = good.clone();
        bad[pos] = value;
        let res = Segment::decode(&reseal(bad));
        assert!(matches!(res, Err(DedupError::Corrupt { .. })), "byte {pos}");
    }
    // More packs than there are.
    let mut bad = good.clone();
    bad[40] = 2;
    assert!(Segment::decode(&reseal(bad)).is_err());
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 64, ..ProptestConfig::default() })]

    #[test]
    fn round_trips_and_detects_any_change(
        packs in prop::collection::vec((any::<u8>(), prop::collection::vec((1u32..5000, 1u32..5000), 0..6)), 0..5),
        pos in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let s = segment(
            packs
                .iter()
                .map(|(seed, sizes)| {
                    let sizes: Vec<(u32, u32)> = sizes.iter().map(|&(a, b)| (a, a.max(b))).collect();
                    pack(*seed, &sizes)
                })
                .collect(),
        );
        let bytes = s.encode().unwrap();
        prop_assert_eq!(&Segment::decode(&bytes).unwrap(), &s);
        let mut bad = bytes.clone();
        let pos = pos.index(bad.len());
        bad[pos] ^= flip;
        prop_assert!(Segment::decode(&bad).is_err());
        prop_assert!(Segment::decode(&bytes[..bytes.len() - 1]).is_err());
    }
}
