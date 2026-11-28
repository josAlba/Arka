//! Ports of the terminal (SDD §11.6 `TerminalHost`): a PTY over SSH or on this computer.
//!
//! The output does not come back as a stream the application would have to poll (it has no
//! runtime): the adapter pushes it into a [`TerminalSink`], from its own task, and ends with
//! exactly one call to [`TerminalSink::ended`].

use std::collections::HashMap;
use std::sync::Arc;

use arka_domain::inventory::AccessKind;
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use chrono::{DateTime, Utc};

use crate::ports::{ConnectorError, ConnectorErrorKind, ResolvedAccess};

/// Columns × rows of a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
}

/// Why a session ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalEnd {
    /// The shell ended (`exit`, or closed from Arka).
    Exited { code: Option<i32> },
    /// The connection dropped: the UI offers "Reconectar".
    Lost { reason: String },
}

/// Receives what a session prints. Called from the adapter's task: it must be cheap.
#[async_trait]
pub trait TerminalSink: Send + Sync {
    /// Raw bytes of the shell (UTF-8 mostly, escape sequences included).
    fn output(&self, data: Vec<u8>);
    /// The last call: the session is over.
    async fn ended(&self, end: TerminalEnd);
}

/// An open session: its input and its size.
#[async_trait]
pub trait TerminalSession: Send + Sync {
    async fn write(&self, data: &[u8]) -> Result<(), ConnectorError>;
    async fn resize(&self, size: TermSize) -> Result<(), ConnectorError>;
    /// Ends the session (idempotent); the sink then gets [`TerminalSink::ended`].
    async fn close(&self);
}

/// Opens PTYs: SSH (the SFTP access) or a local shell (the access `Local`).
#[async_trait]
pub trait TerminalHost: Send + Sync {
    fn supports(&self, access: AccessKind) -> bool;
    async fn open(
        &self,
        conn: &ResolvedAccess,
        cwd: Option<&RemotePath>,
        size: TermSize,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalSession>, ConnectorError>;
}

/// The hosts by access kind (OCP: a new kind registers its host, nothing else changes).
#[derive(Default, Clone)]
pub struct TerminalHosts {
    hosts: HashMap<AccessKind, Arc<dyn TerminalHost>>,
}

impl TerminalHosts {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Registers `host` for every kind it supports among `kinds`.
    #[must_use]
    pub fn with(mut self, kinds: &[AccessKind], host: Arc<dyn TerminalHost>) -> Self {
        for kind in kinds.iter().copied().filter(|k| host.supports(*k)) {
            self.hosts.insert(kind, Arc::clone(&host));
        }
        self
    }

    #[must_use]
    pub fn supports(&self, kind: AccessKind) -> bool {
        self.hosts.contains_key(&kind)
    }

    pub fn host(&self, kind: AccessKind) -> Result<&Arc<dyn TerminalHost>, ConnectorError> {
        self.hosts.get(&kind).ok_or_else(|| {
            ConnectorError::new(
                ConnectorErrorKind::Unsupported,
                format!("no terminal for {kind} accesses"),
            )
        })
    }
}

/// `14:02` in the time zone of this computer (the activity entry of a session).
pub trait LocalTime: Send + Sync {
    fn hh_mm(&self, at: DateTime<Utc>) -> String;
}

/// UTC (tests).
#[derive(Debug, Clone, Copy, Default)]
pub struct UtcTime;

impl LocalTime for UtcTime {
    fn hh_mm(&self, at: DateTime<Utc>) -> String {
        at.format("%H:%M").to_string()
    }
}
