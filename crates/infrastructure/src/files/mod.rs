//! The file explorer (SDD §14.12): the transfer queue (uploads, downloads and deletions in
//! the background, 2 at a time per server), what the user dropped from the Finder / Explorer
//! and the SHA-256 of the editor. `RemoteFs` itself lives with the connectors.

mod local;
mod queue;

pub use local::{LocalTreeInspector, Sha256Hasher};
pub use queue::{QueueConfig, TokioTransferQueue};
