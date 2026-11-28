//! `OpenTerminal` and `CloseTerminal` (SDD §14.11): the life of a session. Its input and its
//! size go straight to [`TerminalSessions`](super::TerminalSessions) (the I/O of a session is
//! not a command: it is not validated, traced or audited key by key).

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use arka_domain::shared::{RunId, ServerId};
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;

use super::TerminalContext;
use super::availability::terminal_access;
use super::dto::{TerminalKindDto, TerminalOpenedDto};
use super::ports::{TermSize, TerminalSink};
use super::sessions::{MAX_SESSIONS, SessionMeta, SessionSink};
use crate::bus::{Command, CommandHandler};
use crate::dto::timestamp;
use crate::error::AppError;
use crate::support::{load_server, parse_id, resolve_access};
use arka_domain::inventory::AccessKind;

/// Opens a terminal on a server (or on this computer), optionally in a folder.
pub struct OpenTerminal {
    pub server_id: String,
    /// Absolute folder to open the shell in (a repository, the root of a task…).
    pub cwd: Option<String>,
    pub size: TermSize,
    /// Where the output goes (the binary channel of the UI).
    pub sink: Arc<dyn TerminalSink>,
}

impl std::fmt::Debug for OpenTerminal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OpenTerminal")
            .field("server_id", &self.server_id)
            .field("cwd", &self.cwd)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

impl OpenTerminal {
    fn cwd(&self) -> Result<Option<RemotePath>, AppError> {
        self.cwd
            .as_deref()
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(RemotePath::new)
            .transpose()
            .map_err(Into::into)
    }
}

impl Command for OpenTerminal {
    type Output = TerminalOpenedDto;
    const NAME: &'static str = "OpenTerminal";
    // Nothing is written in a transaction: only the activity entry, when it ends.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ServerId>(&self.server_id)?;
        self.cwd()?;
        Ok(())
    }
}

pub struct OpenTerminalHandler {
    ctx: TerminalContext,
}

impl OpenTerminalHandler {
    #[must_use]
    pub fn new(ctx: &TerminalContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

/// A new session id (time-ordered, like every id of Arka).
fn new_terminal_id() -> String {
    format!("term-{}", RunId::new())
}

#[async_trait]
impl CommandHandler<OpenTerminal> for OpenTerminalHandler {
    async fn handle(&self, cmd: OpenTerminal) -> Result<TerminalOpenedDto, AppError> {
        let ctx = &self.ctx;
        let cwd = cmd.cwd()?;
        let server = load_server(&*ctx.servers, parse_id(&cmd.server_id)?).await?;
        let kind = terminal_access(&server).map_err(|u| AppError::Connector {
            transient: false,
            code: u.code(),
            message: format!("{} cannot open a terminal ({})", server.name(), u.code()),
        })?;
        if ctx.sessions.len() >= MAX_SESSIONS {
            return Err(AppError::Unavailable(format!(
                "too many terminals open (at most {MAX_SESSIONS})"
            )));
        }
        let host = ctx.hosts.host(kind)?;
        let access = server
            .access(kind)
            .ok_or_else(|| AppError::Internal("the access of the terminal vanished".into()))?;
        let conn = resolve_access(
            &*ctx.secrets,
            server.id(),
            server.host(),
            access,
            ctx.connect_timeout,
        )
        .await?;
        let opened_at = ctx.clock.now();
        let id = new_terminal_id();
        let sink = Arc::new(SessionSink {
            meta: SessionMeta {
                id: id.clone(),
                server_name: server.name().to_string(),
                opened_at,
            },
            ui: cmd.sink,
            sessions: Arc::clone(&ctx.sessions),
            activity: Arc::clone(&ctx.activity),
            clock: Arc::clone(&ctx.clock),
            time: Arc::clone(&ctx.time),
            done: AtomicBool::new(false),
        });
        let session = host
            .open(&conn, cwd.as_ref(), cmd.size, sink.clone())
            .await?;
        sink.register(server.id(), Arc::from(session));
        tracing::info!(terminal_id = %id, server_id = %server.id(), local = kind == AccessKind::Local, "terminal opened");
        Ok(TerminalOpenedDto {
            terminal_id: id,
            server_id: server.id().to_string(),
            server_name: server.name().to_string(),
            kind: if kind == AccessKind::Local {
                TerminalKindDto::Local
            } else {
                TerminalKindDto::Ssh
            },
            cwd: cwd.map(|c| c.as_str().to_owned()),
            opened_at: timestamp(opened_at),
        })
    }
}

/// Closes a terminal (its tab closed). Idempotent: a session that already ended is fine.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct CloseTerminal {
    pub terminal_id: String,
}

impl Command for CloseTerminal {
    type Output = ();
    const NAME: &'static str = "CloseTerminal";
    const TRANSACTIONAL: bool = false;
}

pub struct CloseTerminalHandler {
    ctx: TerminalContext,
}

impl CloseTerminalHandler {
    #[must_use]
    pub fn new(ctx: &TerminalContext) -> Self {
        Self { ctx: ctx.clone() }
    }
}

#[async_trait]
impl CommandHandler<CloseTerminal> for CloseTerminalHandler {
    async fn handle(&self, cmd: CloseTerminal) -> Result<(), AppError> {
        if let Some(session) = self.ctx.sessions.remove(&cmd.terminal_id) {
            session.close().await;
        }
        Ok(())
    }
}
