//! Read-only Git (SDD §6.14, ReadOnly mode): the metadata of `.git` downloaded from a server
//! that cannot run `git` (FTP, or SSH without exec) and read here with `gix`.
//!
//! - [`mirror`] plans the incremental download: objects once, refs and the index when they
//!   change; never hooks, LFS objects nor submodules.
//! - [`read`] reads the mirror: branch, upstream, ahead/behind, the graph, a commit and the
//!   index. The changes of the working tree are *probable*: the sizes and dates of the index
//!   against the remote listing ([`read::probable_changes`]), like the quick check of
//!   `git status`.

pub mod mirror;
pub mod read;

pub use mirror::{MAX_MIRROR_BYTES, Manifest, MirrorPlan, RemoteFile, local_path, plan, wanted};
pub use read::{IndexEntry, WorktreeFile, commit, graph, index_entries, probable_changes, status};

#[cfg(test)]
mod tests;
