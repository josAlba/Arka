//! Deduplicated repositories (ADR-013, SDD §10.15, §12.4): the adapters of
//! [`arka_application::storage::dedup::DedupRepositories`] and of
//! [`arka_application::ports::VersionReader`] on top of the `arka-dedup` format and the
//! [`arka_application::storage::objects::RepositoryObjects`] of every destination family.
//!
//! - [`DedupService`]: opens the repository of a destination (initialising it), takes the
//!   locks, keeps the local index cache up to date, writes versions, reads them, adopts the
//!   tree of a run interrupted after its commit and finds the trees for `RebuildCatalog`.
//! - [`KeychainDedupKeys`]: the deduplication key of this installation, in the keychain.
//! - [`FormatVersionReader`]: reads a version whatever its format.

mod check;
mod export;
mod keyring;
mod keys;
mod prune;
mod reader;
mod readers;
mod replicate;
mod repo;
mod service;
mod writer;

pub use keys::{DEDUP_KEY_SECRET, KeychainDedupKeys};
pub use reader::FormatVersionReader;
pub use service::{DedupService, DedupServiceDeps, restore_tool_name};
