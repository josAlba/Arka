//! Packs (format §5): round trips, and every corruption of the table or a blob is caught.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io::Cursor;

use arka_dedup::chunker::MAX;
use arka_dedup::pack::{
    BlobCompressor, FLAG_ZSTD, HEADER_LEN, PackHeader, PackReader, PackWriter, TARGET_SIZE,
    decode_blob, pack_id_of,
};
use arka_dedup::{DedupError, Keys};
use proptest::prelude::*;

use common::{VECTOR_REPO_ID, splitmix, vector_key};

fn header(keys: &Keys) -> PackHeader {
    PackHeader {
        key_id: keys.key_id(),
        repo_id: VECTOR_REPO_ID,
    }
}

/// Some chunks: random (stored raw) or repetitive (compressed).
fn chunks(seed: u64, sizes: &[(usize, bool)]) -> Vec<Vec<u8>> {
    sizes
        .iter()
        .enumerate()
        .map(|(i, &(n, text))| {
            if text {
                b"Arka backups. ".iter().copied().cycle().take(n).collect()
            } else {
                splitmix(seed.wrapping_add(i as u64), n)
            }
        })
        .collect()
}

fn build(keys: &Keys, data: &[Vec<u8>]) -> (Vec<u8>, arka_dedup::pack::PackSummary) {
    let mut c = BlobCompressor::new().unwrap();
    let mut w = PackWriter::new(Vec::new(), header(keys)).unwrap();
    for d in data {
        let id = keys.chunk_id(d);
        if !w.contains(&id) {
            w.add(&mut c, id, d).unwrap();
        }
    }
    w.finish().unwrap()
}

/// Either opening fails or reading every chunk back (with the HMAC) does.
fn rejected(bytes: Vec<u8>, keys: &Keys) -> bool {
    match PackReader::open(Cursor::new(bytes)) {
        Err(DedupError::Corrupt { .. } | DedupError::Unsupported { .. }) => true,
        Err(e) => panic!("unexpected error {e}"),
        Ok(mut r) => r.verify(Some(keys)).is_err(),
    }
}

#[test]
fn round_trip() {
    let keys = vector_key().derive();
    let data = chunks(
        1,
        &[(10, true), (70_000, false), (300_000, true), (1, false)],
    );
    let (bytes, summary) = build(&keys, &data);
    assert_eq!(summary.size, bytes.len() as u64);
    assert_eq!(pack_id_of(&bytes[..]).unwrap().0, summary.sha256);

    let mut r = PackReader::open(Cursor::new(bytes)).unwrap();
    assert_eq!(r.header(), &header(&keys));
    assert_eq!(r.entries(), &summary.entries[..]);
    r.verify(Some(&keys)).unwrap();
    for (i, d) in data.iter().enumerate() {
        assert_eq!(&r.read_chunk(i, Some(&keys)).unwrap(), d);
        assert_eq!(r.entries()[i].id, keys.chunk_id(d));
    }
    // Text is compressed, random bytes are not.
    assert!(r.entries()[2].flags & FLAG_ZSTD != 0);
    assert!(r.entries()[2].stored_len < 300_000 / 10);
    assert_eq!(r.entries()[1].flags, 0);
    assert_eq!(r.entries()[1].stored_len, 70_000);
}

#[test]
fn an_empty_pack_is_valid() {
    let keys = vector_key().derive();
    let (bytes, summary) = build(&keys, &[]);
    assert_eq!(bytes.len(), HEADER_LEN + 16);
    let r = PackReader::open(Cursor::new(bytes)).unwrap();
    assert!(r.entries().is_empty() && summary.entries.is_empty());
}

#[test]
fn the_writer_refuses_bad_input() {
    let keys = vector_key().derive();
    let mut c = BlobCompressor::new().unwrap();
    let mut w = PackWriter::new(Vec::new(), header(&keys)).unwrap();
    assert!(matches!(c.blob(&[]), Err(DedupError::Invalid(_))));
    assert!(matches!(
        c.blob(&vec![0; MAX + 1]),
        Err(DedupError::Invalid(_))
    ));
    let id = keys.chunk_id(b"x");
    w.add(&mut c, id, b"x").unwrap();
    assert!(matches!(
        w.add(&mut c, id, b"x"),
        Err(DedupError::Invalid(_))
    ));
}

#[test]
fn packs_fill_up_to_their_target() {
    let keys = vector_key().derive();
    let mut c = BlobCompressor::new().unwrap();
    let mut w = PackWriter::new(Vec::new(), header(&keys)).unwrap();
    let mut i = 0u64;
    while !w.is_full() {
        let d = splitmix(i, MAX);
        let blob = c.blob(&d).unwrap();
        assert!(w.fits(blob.bytes.len()));
        w.add_blob(keys.chunk_id(&d), &blob).unwrap();
        i += 1;
    }
    assert!(w.closed_size() >= TARGET_SIZE);
    let (bytes, _) = w.finish().unwrap();
    assert!(bytes.len() as u64 <= arka_dedup::pack::MAX_SIZE);
    PackReader::open(Cursor::new(bytes))
        .unwrap()
        .verify(Some(&keys))
        .unwrap();
}

#[test]
fn every_byte_of_the_table_and_header_is_checked() {
    let keys = vector_key().derive();
    let data = chunks(7, &[(5_000, true), (3_000, false), (20_000, true)]);
    let (bytes, summary) = build(&keys, &data);
    let table_start = bytes.len() - summary.entries.len() * 48 - 16;
    let positions = (0..HEADER_LEN).chain(table_start..bytes.len());
    for pos in positions {
        // Bytes 12..36 (key id and repo id) are not checked by the pack alone: the key id
        // only selects the HMAC key and the repo id is checked by whoever opens the pack.
        if (12..36).contains(&pos) {
            continue;
        }
        for flip in [0x01u8, 0x80, 0xff] {
            let mut bad = bytes.clone();
            bad[pos] ^= flip;
            assert!(
                rejected(bad, &keys),
                "flipping {flip:#x} at {pos} went unnoticed"
            );
        }
    }
}

#[test]
fn truncated_or_extended_packs_are_rejected() {
    let keys = vector_key().derive();
    let (bytes, _) = build(&keys, &chunks(3, &[(4_000, false), (9_000, true)]));
    for cut in [
        0,
        1,
        HEADER_LEN,
        HEADER_LEN + 16,
        bytes.len() / 2,
        bytes.len() - 1,
    ] {
        assert!(rejected(bytes[..cut].to_vec(), &keys), "truncated at {cut}");
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(rejected(longer, &keys));
    let mut shifted = vec![0u8];
    shifted.extend_from_slice(&bytes);
    assert!(rejected(shifted, &keys));
}

#[test]
fn a_zstd_blob_without_checksum_is_rejected() {
    let keys = vector_key().derive();
    let raw = vec![b'a'; 5000];
    let frame = zstd::bulk::compress(&raw, 3).unwrap(); // no checksum flag
    let entry = arka_dedup::pack::PackEntry {
        id: keys.chunk_id(&raw),
        kind: 1,
        flags: FLAG_ZSTD,
        offset: HEADER_LEN as u32,
        stored_len: frame.len() as u32,
        raw_len: raw.len() as u32,
    };
    assert!(decode_blob(&entry, &frame).is_err());
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 48, ..ProptestConfig::default() })]

    #[test]
    fn round_trips_any_set_of_chunks(
        seed in any::<u64>(),
        sizes in prop::collection::vec((1usize..200_000, any::<bool>()), 0..12),
    ) {
        let keys = vector_key().derive();
        let data = chunks(seed, &sizes);
        let (bytes, summary) = build(&keys, &data);
        let mut r = PackReader::open(Cursor::new(bytes)).unwrap();
        prop_assert_eq!(r.entries(), &summary.entries[..]);
        r.verify(Some(&keys)).unwrap();
        for (i, e) in summary.entries.clone().iter().enumerate() {
            let raw = r.read_chunk(i, None).unwrap();
            prop_assert_eq!(keys.chunk_id(&raw), e.id);
        }
    }

    /// Any single-byte change anywhere in a pack is caught (header ids excepted).
    #[test]
    fn any_byte_change_is_caught(
        seed in any::<u64>(),
        pos in any::<prop::sample::Index>(),
        flip in 1u8..=255,
    ) {
        let keys = vector_key().derive();
        let (bytes, _) = build(&keys, &chunks(seed, &[(3_000, true), (2_000, false), (40_000, true)]));
        let pos = pos.index(bytes.len());
        prop_assume!(!(12..36).contains(&pos));
        let mut bad = bytes;
        bad[pos] ^= flip;
        prop_assert!(rejected(bad, &keys));
    }

    /// Garbage never makes the reader panic.
    #[test]
    fn garbage_never_panics(bytes in prop::collection::vec(any::<u8>(), 0..4096), tail in any::<bool>()) {
        let mut bytes = bytes;
        if tail {
            // Give it a plausible trailer so that the table parser runs.
            let n = (bytes.len().saturating_sub(52) / 48) as u32;
            bytes.extend_from_slice(&n.to_le_bytes());
            bytes.extend_from_slice(&(n * 48 + 16).to_le_bytes());
            bytes.extend_from_slice(b"ARKAEND1");
        }
        if let Ok(mut r) = PackReader::open(Cursor::new(bytes)) {
            let _ = r.verify(None);
        }
    }
}
