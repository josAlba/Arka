//! Whether a server can open a terminal, and through which access (SDD §14.11): the SSH login
//! of its SFTP access (with a **confirmed** host key) or, for "Este Mac", the local shell.
//! The UI disables its entry points with the reason (`ListTerminalTargets`); the
//! `OpenTerminal` handler applies the same rule.

use arka_domain::inventory::{Access, AccessKind, Server};

/// Why a server cannot open a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unavailable {
    /// It has SSH (SFTP), but its host key was never confirmed: test the access first.
    HostKeyUnknown,
    /// Only FTP: "FTP no permite abrir una terminal".
    FtpOnly,
    /// Only databases (and maybe Docker): no shell to open.
    DatabaseOnly,
    /// Nothing that gives a shell (e.g. only Docker).
    NoShell,
}

/// The access a terminal of `server` uses: [`AccessKind::Local`] or [`AccessKind::Sftp`].
pub fn terminal_access(server: &Server) -> Result<AccessKind, Unavailable> {
    if server.has_access(AccessKind::Local) {
        return Ok(AccessKind::Local);
    }
    if let Some(Access::Sftp { host_key, .. }) = server.access(AccessKind::Sftp) {
        return if host_key.is_some() {
            Ok(AccessKind::Sftp)
        } else {
            Err(Unavailable::HostKeyUnknown)
        };
    }
    if server.has_access(AccessKind::Ftp) {
        return Err(Unavailable::FtpOnly);
    }
    if server
        .accesses()
        .iter()
        .any(|a| a.kind().supports_databases())
    {
        return Err(Unavailable::DatabaseOnly);
    }
    Err(Unavailable::NoShell)
}

impl Unavailable {
    /// Stable code (`IpcError.code` when `OpenTerminal` refuses, and the reason of the UI).
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::HostKeyUnknown => "HostKeyUnknown",
            Self::FtpOnly => "TerminalFtpOnly",
            Self::DatabaseOnly => "TerminalDatabaseOnly",
            Self::NoShell => "TerminalUnsupported",
        }
    }
}
