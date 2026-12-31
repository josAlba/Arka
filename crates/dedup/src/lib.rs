//! # arka-dedup
//!
//! The format of Arka's **deduplicated repositories** (ADR-013), as specified in
//! `docs/format/arka-dedup-1.md`, which is normative: if this code and that text disagree,
//! the code is wrong.
//!
//! Like `arka-engines`, this crate is a low-level layer: it is **synchronous** (callers run it
//! inside `spawn_blocking`), it never touches the network and it knows nothing about Arka's
//! domain or application layers. It only reads and writes bytes, local files and SQLite.
//!
//! - [`keys`]: the deduplication key `K` and what derives from it (chunk-id key, gear table,
//!   key id).
//! - [`chunker`]: keyed FastCDC (content-defined chunking) and chunk ids.
//! - [`pack`]: packs of zstd-compressed chunks with their table at the end.
//! - [`segment`]: index segments (which chunk lives in which pack).
//! - [`tree`]: the version tree (the version index of SDD §12.3, format 3).
//! - [`cache`]: the local index cache of a repository, with reference counts and
//!   per-segment confirmation.
//! - [`crypto`]: the `age` encryption of the objects of a destination that encrypts, with
//!   reads of a range of a pack that only decrypt the chunks that hold it.
//! - [`repo`]: `repo.json`, the plaintext of `key.age`, the lock file and object names.
//! - [`local_name`]: the names to write on Windows for files whose own name it refuses.
//! - [`meta_mac`]: the MAC of `key.age` and of the configuration snapshots.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod cache;
pub mod chunker;
pub mod crypto;
mod error;
pub mod hex;
pub mod keys;
pub mod local_name;
pub mod meta_mac;
pub mod pack;
pub mod repo;
pub mod segment;
pub mod tree;

pub use error::DedupError;
pub use keys::{ChunkId, DedupKey, KeyId, Keys, PackId};

/// Result of this crate.
pub type Result<T, E = DedupError> = std::result::Result<T, E>;

/// Version of the repository format implemented here (`repo.json`, `format_version`).
pub const FORMAT_VERSION: u32 = 1;
