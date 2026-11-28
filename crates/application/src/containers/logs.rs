//! The open log streams of containers (RF-32): an id per stream and its cancellation. The
//! logs themselves never pass through here: they go from the adapter to the sink of the UI.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio_util::sync::CancellationToken;

use super::ports::{LogSink, LogsEnd};

/// At most this many streams open at once.
pub const MAX_LOG_STREAMS: usize = 8;

/// The open streams.
#[derive(Debug, Default)]
pub struct ContainerLogSessions {
    open: Mutex<HashMap<String, CancellationToken>>,
}

impl ContainerLogSessions {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.map().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map().is_empty()
    }

    pub(crate) fn insert(&self, id: String, cancel: CancellationToken) {
        self.map().insert(id, cancel);
    }

    pub(crate) fn remove(&self, id: &str) {
        self.map().remove(id);
    }

    /// Cancels a stream (its sink then gets `Closed`). `false` if it was not open.
    pub fn close(&self, id: &str) -> bool {
        match self.map().remove(id) {
            Some(cancel) => {
                cancel.cancel();
                true
            }
            None => false,
        }
    }

    /// Cancels every stream (the app quits).
    pub fn close_all(&self) {
        for (_, cancel) in self.map().drain() {
            cancel.cancel();
        }
    }
}

/// Forgets the stream when it ends, then tells the UI.
pub(crate) struct SessionSink {
    pub id: String,
    pub sessions: Arc<ContainerLogSessions>,
    pub ui: Arc<dyn LogSink>,
}

impl LogSink for SessionSink {
    fn chunk(&self, stderr: bool, data: Vec<u8>) {
        self.ui.chunk(stderr, data);
    }

    fn ended(&self, end: LogsEnd) {
        self.sessions.remove(&self.id);
        self.ui.ended(end);
    }
}
