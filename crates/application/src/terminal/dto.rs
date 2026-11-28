//! Contract of the terminal (SDD §14.11, §15): what `OpenTerminal` returns, the availability
//! of each server and the end of a session (sent once on its own channel).

use super::availability::Unavailable;
use super::ports::TerminalEnd;

macro_rules! ipc_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[cfg_attr(
            feature = "ipc",
            derive(serde::Serialize, serde::Deserialize, specta::Type),
            serde(rename_all = "camelCase")
        )]
        pub enum $name { $($(#[$vmeta])* $variant),+ }
    };
}

ipc_enum!(
    /// `'ssh' | 'local'`: a shell on the server, or on this computer ("Este Mac").
    TerminalKindDto { Ssh, Local }
);

ipc_enum!(
    /// Why a server cannot open a terminal (the UI shows it on the disabled button).
    TerminalUnavailableDto {
        /// SSH whose host key was never confirmed: test the access first.
        HostKeyUnknown,
        /// "FTP no permite abrir una terminal".
        FtpOnly,
        /// Only databases.
        DatabaseOnly,
        /// No access that gives a shell.
        NoShell
    }
);

impl From<Unavailable> for TerminalUnavailableDto {
    fn from(u: Unavailable) -> Self {
        match u {
            Unavailable::HostKeyUnknown => Self::HostKeyUnknown,
            Unavailable::FtpOnly => Self::FtpOnly,
            Unavailable::DatabaseOnly => Self::DatabaseOnly,
            Unavailable::NoShell => Self::NoShell,
        }
    }
}

ipc_enum!(
    /// `'exited' | 'lost'`.
    TerminalEndReasonDto {
        /// The shell ended (`exit`, or the tab was closed).
        Exited,
        /// The connection dropped: "Reconectar".
        Lost
    }
);

/// Output of `OpenTerminal`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TerminalOpenedDto {
    pub terminal_id: String,
    pub server_id: String,
    pub server_name: String,
    pub kind: TerminalKindDto,
    /// The folder it was opened in (`None`: the home folder).
    pub cwd: Option<String>,
    pub opened_at: String,
}

/// Output of `ListTerminalTargets`: one per server.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TerminalTargetDto {
    pub server_id: String,
    /// `None` when the server cannot open a terminal.
    pub kind: Option<TerminalKindDto>,
    pub unavailable: Option<TerminalUnavailableDto>,
}

/// The end of a session (sent once, on the channel of that session).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TerminalEndDto {
    pub reason: TerminalEndReasonDto,
    /// Exit code of the shell, when it reported one.
    pub code: Option<i32>,
    /// Why the connection dropped (English, technical).
    pub message: Option<String>,
}

impl TerminalEndDto {
    #[must_use]
    pub fn of(end: &TerminalEnd) -> Self {
        match end {
            TerminalEnd::Exited { code } => Self {
                reason: TerminalEndReasonDto::Exited,
                code: *code,
                message: None,
            },
            TerminalEnd::Lost { reason } => Self {
                reason: TerminalEndReasonDto::Lost,
                code: None,
                message: Some(reason.clone()),
            },
        }
    }
}
