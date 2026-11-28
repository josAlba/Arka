//! Interactive terminals (SDD §14.11, RF-43): a PTY on a server over SSH ([`ssh`]) or on this
//! computer ([`local`], `portable-pty`: the login shell on macOS/Linux, PowerShell over ConPTY
//! on Windows).
//!
//! Both kinds give the same [`PtySession`]: input and resizes go down through the session,
//! and everything the shell prints comes up as [`PtyEvent`]s on a bounded channel (when the
//! reader falls behind, the PTY is not read any further: SSH flow control or the kernel
//! buffer hold the shell back). The last event is always [`PtyEvent::Exited`] or
//! [`PtyEvent::Lost`], and then the channel closes.
//!
//! Privacy: nothing that is typed or shown is logged here (only sizes and outcomes).

pub mod local;
pub mod ssh;

use std::sync::Arc;

use tokio::sync::mpsc;

use crate::common::{EngineError, Result};

/// Events buffered between the PTY and its reader.
pub(crate) const EVENT_BUFFER: usize = 64;
/// Bytes read from the PTY at a time.
pub(crate) const READ_CHUNK: usize = 16 * 1024;
/// `TERM` of every session (xterm.js speaks it, with 256 colours and truecolor).
pub const TERM: &str = "xterm-256color";

/// Columns × rows of a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    pub cols: u16,
    pub rows: u16,
}

impl PtySize {
    /// Sizes outside `1..=1000` are clamped (a hidden panel can report zero).
    #[must_use]
    pub fn clamped(self) -> Self {
        Self {
            cols: self.cols.clamp(1, 1000),
            rows: self.rows.clamp(1, 1000),
        }
    }
}

/// What a session reports.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyEvent {
    /// Bytes printed by the shell (stdout and stderr, as a terminal shows them).
    Output(Vec<u8>),
    /// The shell ended (`exit`, closed by the user or killed by a signal).
    Exited { code: Option<i32> },
    /// The connection dropped without the shell ending (network, server restarted).
    Lost { reason: String },
}

/// The control side of a session (the PTY of one shell). Cloning it is cheap: every clone
/// controls the same session.
#[derive(Clone)]
pub struct PtySession {
    inner: Arc<Inner>,
}

enum Inner {
    Ssh(ssh::SshControl),
    Local(local::LocalControl),
}

impl std::fmt::Debug for PtySession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let kind = match &*self.inner {
            Inner::Ssh(_) => "ssh",
            Inner::Local(_) => "local",
        };
        f.debug_struct("PtySession")
            .field("kind", &kind)
            .finish_non_exhaustive()
    }
}

impl PtySession {
    fn new(inner: Inner) -> Self {
        Self {
            inner: Arc::new(inner),
        }
    }

    /// Sends input (keys, pasted text) to the shell.
    pub async fn write(&self, data: &[u8]) -> Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        match &*self.inner {
            Inner::Ssh(c) => c.write(data).await,
            Inner::Local(c) => c.write(data).await,
        }
    }

    /// The terminal changed size (`window-change` over SSH, `TIOCSWINSZ` / ConPTY locally).
    pub async fn resize(&self, size: PtySize) -> Result<()> {
        let size = size.clamped();
        match &*self.inner {
            Inner::Ssh(c) => c.resize(size).await,
            Inner::Local(c) => c.resize(size).await,
        }
    }

    /// Ends the session: closes the channel and disconnects (SSH) or kills the shell (local).
    /// Idempotent. The event channel then ends with [`PtyEvent::Exited`].
    pub async fn close(&self) {
        match &*self.inner {
            Inner::Ssh(c) => c.close().await,
            Inner::Local(c) => c.close().await,
        }
    }
}

/// An open session and its events.
pub type OpenedPty = (PtySession, mpsc::Receiver<PtyEvent>);

/// Rejects a working directory with control characters (it goes into a shell command over
/// SSH and into `chdir` locally).
pub(crate) fn check_cwd(cwd: &str) -> Result<()> {
    if cwd.is_empty() || cwd.chars().any(char::is_control) {
        return Err(EngineError::InvalidInput(
            "the working directory of a terminal cannot contain control characters".to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_are_clamped() {
        assert_eq!(
            PtySize { cols: 0, rows: 0 }.clamped(),
            PtySize { cols: 1, rows: 1 }
        );
        assert_eq!(
            PtySize {
                cols: 5000,
                rows: 40
            }
            .clamped(),
            PtySize {
                cols: 1000,
                rows: 40
            }
        );
    }

    #[test]
    fn control_characters_are_rejected_in_the_cwd() {
        assert!(check_cwd("/var/www/shop").is_ok());
        assert!(check_cwd("/var/www/it's here").is_ok());
        assert!(check_cwd("").is_err());
        assert!(check_cwd("/tmp\nrm -rf /").is_err());
        assert!(check_cwd("/tmp\0").is_err());
    }
}
