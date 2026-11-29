//! Helpers shared by the tests of `arka-dedup`.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{self, Read};

use arka_dedup::DedupKey;

/// The key of the test vectors: the 32 bytes 0x00 to 0x1f.
pub fn vector_key() -> DedupKey {
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        *b = i as u8;
    }
    DedupKey::from_bytes(k)
}

/// `repo_id` of the test vectors.
pub const VECTOR_REPO_ID: [u8; 16] = [
    0x01, 0x93, 0x7a, 0x2e, 0x5c, 0x1f, 0x7c, 0x3e, 0x9a, 0x10, 0x2b, 0x6f, 0x0d, 0x8e, 0x4c, 0x11,
];

/// SplitMix64 bytes (format §10): each step adds 0x9e3779b97f4a7c15 to the state and mixes
/// it; the outputs are written little-endian and the stream is cut at `len`.
pub fn splitmix(seed: u64, len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 8);
    let mut state = seed;
    while out.len() < len {
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        out.extend_from_slice(&z.to_le_bytes());
    }
    out.truncate(len);
    out
}

/// A reader that never returns more than `step` bytes per call.
pub struct Trickle<'a> {
    pub data: &'a [u8],
    pub step: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.step.min(buf.len()).min(self.data.len());
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Chunk lengths of `data` read through a [`Trickle`].
pub fn stream_cuts(gear: &arka_dedup::chunker::Gear, data: &[u8], step: usize) -> Vec<usize> {
    let mut chunker = arka_dedup::chunker::Chunker::new();
    let mut cuts = Vec::new();
    chunker
        .chunk_reader::<_, io::Error>(gear, Trickle { data, step }, |c| {
            cuts.push(c.len());
            Ok(())
        })
        .unwrap();
    cuts
}
