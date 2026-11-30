//! A neutral pacing hook: the engines know nothing about bandwidth limits, but the callers
//! that do can make an upload wait between chunks (SDD §10.17). The hook gets the bytes of
//! the chunk about to be sent and returns when it may go.

use std::sync::Arc;

use futures_util::future::BoxFuture;

/// Waits before sending `bytes` (see the module docs).
pub type Pace = Arc<dyn Fn(u64) -> BoxFuture<'static, ()> + Send + Sync>;

/// The size of the chunks a paced body is cut into (64 KiB, SDD §10.17).
pub const PACE_CHUNK: usize = 64 * 1024;
