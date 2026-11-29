//! Throughput of chunking + chunk ids on one core (ADR-013: target ≥ 400 MB/s per core on
//! Apple Silicon). Not a correctness test: run it in release and read the numbers.
//!
//! `cargo test -p arka-dedup --release --test throughput -- --ignored --nocapture`
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::io;
use std::time::Instant;

use arka_dedup::chunker::{Chunker, chunk_file};

#[test]
#[ignore = "benchmark: run in release with --nocapture"]
fn chunk_and_hmac_throughput() {
    const LEN: usize = 512 * 1024 * 1024;
    let data = common::splitmix(42, LEN);
    let keys = common::vector_key().derive();
    let mut chunker = Chunker::new();
    let mb = LEN as f64 / 1e6;

    let mut best = [f64::MAX; 3];
    for _ in 0..3 {
        let t = Instant::now();
        let mut n = 0usize;
        chunker
            .chunk_reader::<_, io::Error>(keys.gear(), &data[..], |c| {
                n += c.len();
                Ok(())
            })
            .unwrap();
        assert_eq!(n, LEN);
        best[0] = best[0].min(t.elapsed().as_secs_f64());

        let t = Instant::now();
        let mut ids = 0usize;
        chunker
            .chunk_reader::<_, io::Error>(keys.gear(), &data[..], |c| {
                std::hint::black_box(keys.chunk_id(c));
                ids += 1;
                Ok(())
            })
            .unwrap();
        best[1] = best[1].min(t.elapsed().as_secs_f64());

        let t = Instant::now();
        let file = chunk_file::<_, io::Error>(&mut chunker, &keys, &data[..], |_| Ok(())).unwrap();
        assert_eq!(file.chunks.len(), ids);
        best[2] = best[2].min(t.elapsed().as_secs_f64());
    }
    println!(
        "chunking only:                     {:7.0} MB/s",
        mb / best[0]
    );
    println!(
        "chunking + HMAC-SHA256 ids:        {:7.0} MB/s",
        mb / best[1]
    );
    println!(
        "chunking + ids + file SHA-256:     {:7.0} MB/s",
        mb / best[2]
    );
}
