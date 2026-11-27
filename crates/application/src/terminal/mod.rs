//! Terminal on a server (SDD §14.11, RF-43): an interactive shell over SSH (the login of the
//! SFTP access, only to a confirmed host key) or, for "Este Mac", the local shell.
//!
//! - `OpenTerminal` / `CloseTerminal` are commands: they check the server, resolve the
//!   secrets, open the PTY through the [`TerminalHost`](ports::TerminalHost) of the access
//!   and leave one activity entry when the session ends.
//! - Input and resizes are the I/O of a session, not commands: they go straight to
//!   [`TerminalSessions`] (the IPC layer calls it for every key).
//! - The output goes to a [`TerminalSink`](ports::TerminalSink) given by the caller (the
//!   binary channel of the UI). Nothing typed or shown is logged or persisted.

mod availability;
mod commands;
pub mod dto;
pub mod ports;
mod queries;
mod sessions;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

pub use availability::{Unavailable, terminal_access};
pub use commands::{CloseTerminal, CloseTerminalHandler, OpenTerminal, OpenTerminalHandler};
pub use queries::{ListTerminalTargets, ListTerminalTargetsHandler};
pub use sessions::{MAX_SESSIONS, TerminalSessions};

use self::ports::{LocalTime, TerminalHosts};
use crate::bus::{CommandBusBuilder, QueryBusBuilder};
use crate::ops::ports::ActivityRecorder;
use crate::ports::{Clock, SecretStore, ServerRepository};

/// The ports of the terminal, assembled by the composition root.
#[derive(Clone)]
pub struct TerminalContext {
    pub sessions: Arc<TerminalSessions>,
    pub hosts: Arc<TerminalHosts>,
    pub servers: Arc<dyn ServerRepository>,
    pub secrets: Arc<dyn SecretStore>,
    /// "Terminal abierta en web-01 (14:02–14:20)".
    pub activity: Arc<dyn ActivityRecorder>,
    pub clock: Arc<dyn Clock>,
    pub time: Arc<dyn LocalTime>,
    /// To connect and log in.
    pub connect_timeout: Duration,
}

/// Registers `OpenTerminal` and `CloseTerminal`.
#[must_use]
pub fn register_commands(builder: CommandBusBuilder, ctx: &TerminalContext) -> CommandBusBuilder {
    builder
        .handler::<OpenTerminal>(Arc::new(OpenTerminalHandler::new(ctx)))
        .handler::<CloseTerminal>(Arc::new(CloseTerminalHandler::new(ctx)))
}

/// Registers `ListTerminalTargets`.
#[must_use]
pub fn register_queries(builder: QueryBusBuilder, ctx: &TerminalContext) -> QueryBusBuilder {
    builder.handler::<ListTerminalTargets>(Arc::new(ListTerminalTargetsHandler::new(ctx)))
}
