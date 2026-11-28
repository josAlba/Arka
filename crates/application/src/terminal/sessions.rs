//! The open terminals, in memory. Like the live progress of the runs, a session is runtime
//! state, not domain state: nothing about it is persisted except one activity entry when it
//! ends ("Terminal abierta en web-01 (14:02–14:20)"). What is typed or shown is never kept.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arka_domain::shared::ServerId;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use super::ports::{LocalTime, TermSize, TerminalEnd, TerminalSession, TerminalSink};
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::Clock;

/// Terminals open at once, at most (a runaway UI cannot exhaust connections).
pub const MAX_SESSIONS: usize = 16;

struct Entry {
    server: ServerId,
    session: Arc<dyn TerminalSession>,
}

/// The registry of open terminals.
#[derive(Default)]
pub struct TerminalSessions {
    inner: Mutex<HashMap<String, Entry>>,
}

impl std::fmt::Debug for TerminalSessions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalSessions")
            .field("open", &self.len())
            .finish()
    }
}

impl TerminalSessions {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub fn contains(&self, id: &str) -> bool {
        self.lock().contains_key(id)
    }

    /// The servers with open terminals (one entry per session).
    #[must_use]
    pub fn servers(&self) -> Vec<ServerId> {
        self.lock().values().map(|e| e.server).collect()
    }

    pub(crate) fn insert(&self, id: String, server: ServerId, session: Arc<dyn TerminalSession>) {
        self.lock().insert(id, Entry { server, session });
    }

    pub(crate) fn remove(&self, id: &str) -> Option<Arc<dyn TerminalSession>> {
        self.lock().remove(id).map(|e| e.session)
    }

    fn get(&self, id: &str) -> Result<Arc<dyn TerminalSession>, AppError> {
        self.lock()
            .get(id)
            .map(|e| Arc::clone(&e.session))
            .ok_or_else(|| AppError::not_found("terminal", id))
    }

    /// Input of the user (keys, paste). Not a CQRS command: it is the I/O of a session.
    pub async fn write(&self, id: &str, data: &[u8]) -> Result<(), AppError> {
        self.get(id)?.write(data).await.map_err(Into::into)
    }

    /// The terminal changed size.
    pub async fn resize(&self, id: &str, size: TermSize) -> Result<(), AppError> {
        self.get(id)?.resize(size).await.map_err(Into::into)
    }

    /// Closes every session (the app quits).
    pub async fn close_all(&self) {
        let sessions: Vec<_> = self.lock().drain().map(|(_, e)| e.session).collect();
        for session in sessions {
            session.close().await;
        }
    }
}

/// What the activity entry of a session needs.
pub(crate) struct SessionMeta {
    pub id: String,
    pub server_name: String,
    pub opened_at: DateTime<Utc>,
}

/// Wraps the sink of the UI: when the session ends it leaves the registry and leaves its
/// activity entry, then the UI is told.
pub(crate) struct SessionSink {
    pub meta: SessionMeta,
    pub ui: Arc<dyn TerminalSink>,
    pub sessions: Arc<TerminalSessions>,
    pub activity: Arc<dyn ActivityRecorder>,
    pub clock: Arc<dyn Clock>,
    pub time: Arc<dyn LocalTime>,
    /// The session ended (it may end before it is even registered).
    pub done: AtomicBool,
}

impl SessionSink {
    /// Registers the session, unless it already ended.
    pub(crate) fn register(&self, server: ServerId, session: Arc<dyn TerminalSession>) {
        self.sessions.insert(self.meta.id.clone(), server, session);
        if self.done.load(Ordering::SeqCst) {
            self.sessions.remove(&self.meta.id);
        }
    }

    fn message(&self, end: &TerminalEnd, closed_at: DateTime<Utc>) -> (ActivityLevel, String) {
        let span = format!(
            "{}–{}",
            self.time.hh_mm(self.meta.opened_at),
            self.time.hh_mm(closed_at)
        );
        let text = format!("Terminal abierta en {} ({span})", self.meta.server_name);
        match end {
            TerminalEnd::Exited { .. } => (ActivityLevel::Info, text),
            TerminalEnd::Lost { .. } => (
                ActivityLevel::Warn,
                format!("{text} · se perdió la conexión"),
            ),
        }
    }
}

#[async_trait]
impl TerminalSink for SessionSink {
    fn output(&self, data: Vec<u8>) {
        self.ui.output(data);
    }

    async fn ended(&self, end: TerminalEnd) {
        if self.done.swap(true, Ordering::SeqCst) {
            return;
        }
        self.sessions.remove(&self.meta.id);
        let at = self.clock.now();
        let (level, message) = self.message(&end, at);
        if let Err(e) = self
            .activity
            .record(
                at,
                ActivityCategory::Terminal,
                level,
                "terminal.session",
                message,
            )
            .await
        {
            tracing::warn!(terminal_id = %self.meta.id, error = %e, "terminal activity not recorded");
        }
        tracing::info!(terminal_id = %self.meta.id, lost = matches!(end, TerminalEnd::Lost { .. }), "terminal ended");
        self.ui.ended(end).await;
    }
}
