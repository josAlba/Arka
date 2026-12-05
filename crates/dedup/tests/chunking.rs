//! Properties of the keyed FastCDC chunker (ADR-013, format §4).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::collections::HashSet;

use arka_dedup::chunker::{MAX, MIN, cut_all};
use proptest::prelude::*;

use common::{splitmix, stream_cuts, vector_key};

fn gear() -> arka_dedup::chunker::Gear {
    vector_key().derive().gear().clone()
}

fn check_bounds(cuts: &[usize], len: usize) {
    assert_eq!(cuts.iter().sum::<usize>(), len);
    if let Some((last, rest)) = cuts.split_last() {
        assert!((1..=MAX).contains(last), "last chunk of {last} bytes");
        for c in rest {
            assert!((MIN + 1..=MAX).contains(c), "chunk of {c} bytes");
        }
    }
}

/// Data with long runs (low entropy), so that some chunks hit `MAX`.
fn runs(seed: u64, len: usize) -> Vec<u8> {
    let noise = splitmix(seed, len / 64 + 1);
    let mut out = Vec::with_capacity(len);
    let mut i = 0;
    while out.len() < len {
        let run = 1 + usize::from(noise[i % noise.len()]) * 40_000;
        out.extend(std::iter::repeat_n(noise[(i + 1) % noise.len()], run));
        i += 2;
    }
    out.truncate(len);
    out
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// Same chunks whatever the read size, and the same twice.
    #[test]
    fn any_read_size_gives_the_same_chunks(
        seed in any::<u64>(),
        len in 0usize..(3 * 1024 * 1024),
        step in prop_oneof![1usize..64, 64usize..70_000, Just(MAX), Just(3 * MAX)],
    ) {
        let g = gear();
        let data = splitmix(seed, len);
        let whole = cut_all(&g, &data);
        prop_assert_eq!(&stream_cuts(&g, &data, step), &whole);
        prop_assert_eq!(&cut_all(&g, &data), &whole);
        check_bounds(&whole, len);
    }

    /// Every cut between MIN and MAX except the last, with random and low-entropy data.
    #[test]
    fn cuts_stay_between_min_and_max(
        seed in any::<u64>(),
        len in 0usize..(20 * 1024 * 1024),
        low_entropy in any::<bool>(),
    ) {
        let data = if low_entropy { runs(seed, len) } else { splitmix(seed, len) };
        check_bounds(&cut_all(&gear(), &data), len);
    }
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 16, ..ProptestConfig::default() })]

    /// Inserting k bytes only changes the chunks around the insertion: the chunks before it
    /// stay, and only a handful after it are new. FastCDC does not promise an exact count:
    /// the rolling hash can resynchronise a few chunks later.
    #[test]
    fn an_insertion_only_changes_neighbouring_chunks(
        seed in any::<u64>(),
        len in (4usize * 1024 * 1024)..(9 * 1024 * 1024),
        at in 0.0f64..1.0,
        k in 1usize..5_000,
    ) {
        let keys = vector_key().derive();
        let a = splitmix(seed, len);
        let p = ((len as f64) * at) as usize;
        let mut b = a[..p].to_vec();
        b.extend(splitmix(seed ^ 0xA5A5, k));
        b.extend_from_slice(&a[p..]);

        let ids = |data: &[u8]| {
            let mut out = Vec::new();
            let mut pos = 0;
            for n in cut_all(keys.gear(), data) {
                out.push((pos, keys.chunk_id(&data[pos..pos + n])));
                pos += n;
            }
            out
        };
        let ia = ids(&a);
        let ib = ids(&b);
        // Chunks that end before the insertion are identical.
        for (i, x) in ia.iter().enumerate() {
            let end = ia.get(i + 1).map_or(len, |c| c.0);
            if end > p { break; }
            prop_assert_eq!(Some(x), ib.get(i));
        }
        let known: HashSet<_> = ia.iter().map(|c| c.1).collect();
        let new = ib.iter().filter(|c| !known.contains(&c.1)).count();
        prop_assert!(new <= 6, "{} new chunks after inserting {} bytes at {}", new, k, p);
    }
}

/// Counterexample found by the Windows runner: four chunks were new, not three. FastCDC
/// only guarantees that the change stays local.
#[test]
fn a_known_insertion_resynchronises_within_six_chunks() {
    let seed = 220_182_753_577_076_209u64;
    let len = 4_310_336usize;
    let at = 0.192_175_076_865_600_87f64;
    let k = 3_413usize;
    let keys = vector_key().derive();
    let a = splitmix(seed, len);
    let p = ((len as f64) * at) as usize;
    let mut b = a[..p].to_vec();
    b.extend(splitmix(seed ^ 0xA5A5, k));
    b.extend_from_slice(&a[p..]);
    let ids = |data: &[u8]| {
        let mut out = Vec::new();
        let mut pos = 0;
        for n in cut_all(keys.gear(), data) {
            out.push((pos, keys.chunk_id(&data[pos..pos + n])));
            pos += n;
        }
        out
    };
    let known: HashSet<_> = ids(&a).into_iter().map(|c| c.1).collect();
    let new = ids(&b)
        .into_iter()
        .filter(|c| !known.contains(&c.1))
        .count();
    assert_eq!(new, 4);
}
