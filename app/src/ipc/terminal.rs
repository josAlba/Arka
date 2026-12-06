//! Terminal (SDD §14.11, §15): `open_terminal` streams the output of the shell over a
//! **binary** channel (`ArrayBuffer`s, no JSON events) and its end over a second channel
//! (sent once). Input and resizes go up as commands; `close_terminal` when the tab closes.
//!
//! Nothing that is typed or shown is logged: only sizes, ids and outcomes.

use std::sync::Arc;

use arka_application::ports::{Clock, SecretStore};
use arka_application::terminal::dto::{TerminalEndDto, TerminalOpenedDto, TerminalTargetDto};
use arka_application::terminal::ports::{LocalTime, TermSize, TerminalEnd, TerminalSink};
use arka_application::terminal::{
    CloseTerminal, ListTerminalTargets, OpenTerminal, TerminalContext, TerminalSessions,
};
use arka_domain::tasks::BackupOptions;
use arka_infrastructure::persistence::Persistence;
use arka_infrastructure::terminal::PtyTerminalHost;
use arka_time::{TimeZone, Timestamp};
use async_trait::async_trait;
use tauri::State;
use tauri::ipc::{Channel, InvokeResponseBody, IpcResponse};

use super::{AppState, IpcError, backend};

/// A chunk of output: raw bytes, an `ArrayBuffer` in JavaScript.
pub struct TerminalChunk(Vec<u8>);

impl specta::Type for TerminalChunk {
    fn definition(_: &mut specta::Types) -> specta::datatype::DataType {
        specta::datatype::DataType::Reference(specta_typescript::define("ArrayBuffer"))
    }
}

impl IpcResponse for TerminalChunk {
    fn body(self) -> tauri::Result<InvokeResponseBody> {
        Ok(InvokeResponseBody::Raw(self.0))
    }
}

/// The two channels of a tab.
struct ChannelSink {
    output: Channel<TerminalChunk>,
    end: Channel<TerminalEndDto>,
}

#[async_trait]
impl TerminalSink for ChannelSink {
    fn output(&self, data: Vec<u8>) {
        if let Err(e) = self.output.send(TerminalChunk(data)) {
            tracing::debug!(error = %e, "terminal output not delivered");
        }
    }

    async fn ended(&self, end: TerminalEnd) {
        if let Err(e) = self.end.send(TerminalEndDto::of(&end)) {
            tracing::debug!(error = %e, "terminal end not delivered");
        }
    }
}

/// `14:02` in the time zone of this computer.
struct SystemLocalTime;

impl LocalTime for SystemLocalTime {
    fn hh_mm(&self, at: Timestamp) -> String {
        at.to_zoned_datetime(TimeZone::system())
            .strftime("%H:%M")
            .to_string()
    }
}

/// The terminal context of the backend (`wiring.rs`).
pub(crate) fn context(
    p: &Persistence,
    secrets: Arc<dyn SecretStore>,
    clock: Arc<dyn Clock>,
) -> TerminalContext {
    use arka_application::terminal::ports::TerminalHosts;
    use arka_domain::inventory::AccessKind;
    TerminalContext {
        sessions: Arc::new(TerminalSessions::new()),
        hosts: Arc::new(TerminalHosts::new().with(
            &[AccessKind::Sftp, AccessKind::Local],
            Arc::new(PtyTerminalHost::new()),
        )),
        servers: p.servers.clone(),
        secrets,
        activity: p.activity_log.clone(),
        clock,
        time: Arc::new(SystemLocalTime),
        connect_timeout: BackupOptions::default().connect_timeout(),
    }
}

/// `ListTerminalTargets`: which servers can open a terminal, and why not.
#[tauri::command]
#[specta::specta]
pub async fn list_terminal_targets(
    state: State<'_, AppState>,
) -> Result<Vec<TerminalTargetDto>, IpcError> {
    Ok(backend(&state).await?.ask(ListTerminalTargets).await?)
}

/// `OpenTerminal`: a shell on the server (or this computer), optionally in `cwd`. The output
/// arrives on `output` and its end, once, on `ended`.
#[tauri::command]
#[specta::specta]
#[allow(clippy::too_many_arguments)]
pub async fn open_terminal(
    state: State<'_, AppState>,
    server_id: String,
    cwd: Option<String>,
    cols: u16,
    rows: u16,
    output: Channel<TerminalChunk>,
    ended: Channel<TerminalEndDto>,
) -> Result<TerminalOpenedDto, IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(OpenTerminal {
            server_id,
            cwd,
            size: TermSize { cols, rows },
            sink: Arc::new(ChannelSink { output, end: ended }),
        })
        .await?)
}

/// Input of the user (keys, paste) for a session.
#[tauri::command]
#[specta::specta]
pub async fn write_terminal(
    state: State<'_, AppState>,
    terminal_id: String,
    data: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .terminals()
        .write(&terminal_id, data.as_bytes())
        .await?)
}

/// The panel changed size.
#[tauri::command]
#[specta::specta]
pub async fn resize_terminal(
    state: State<'_, AppState>,
    terminal_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .terminals()
        .resize(&terminal_id, TermSize { cols, rows })
        .await?)
}

/// `CloseTerminal`: the tab closed.
#[tauri::command]
#[specta::specta]
pub async fn close_terminal(
    state: State<'_, AppState>,
    terminal_id: String,
) -> Result<(), IpcError> {
    Ok(backend(&state)
        .await?
        .dispatch(CloseTerminal { terminal_id })
        .await?)
}

/// Closes every session: the page (re)loaded, so no tab can still be showing them.
#[tauri::command]
#[specta::specta]
pub async fn close_all_terminals(state: State<'_, AppState>) -> Result<(), IpcError> {
    backend(&state).await?.terminals().close_all().await;
    Ok(())
}

/// A link clicked in the output of a terminal, in the system browser. Only `http(s)` (never
/// a file or a custom scheme a server could print).
#[tauri::command]
#[specta::specta]
pub async fn open_terminal_link(url: String) -> Result<(), IpcError> {
    let lower = url.trim().to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://"))
        || url.chars().any(char::is_control)
    {
        return Err(IpcError::from(arka_application::AppError::Validation(
            arka_domain::DomainError::InvalidValue {
                field: "url",
                reason: "only http and https links open".to_owned(),
            },
        )));
    }
    tauri_plugin_opener::open_url(url.trim(), None::<&str>)
        .map_err(|e| IpcError::internal(format!("cannot open the link: {e}")))
}
