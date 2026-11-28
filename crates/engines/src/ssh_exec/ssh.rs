//! `exec` over an authenticated SSH session (the login of the SFTP access, with its TOFU
//! check). One session serves many runs: each run opens its own channel.

use std::sync::Arc;
use std::time::Duration;

use russh::ChannelMsg;
use russh::client::Handle;

use super::{ExecLimits, ExecOutput, ExecRequest, MAX_STDERR, command_line, push_capped};
use crate::common::{CancellationToken, EngineError, Result};
use crate::ssh_tunnel::{Checker, SshTunnelInfo, connect_ssh, map_ssh_err};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

/// The message of a refused `exec` request.
pub const EXEC_REFUSED: &str = "ssh: the server does not allow running commands (exec)";

/// An SSH session ready to run commands.
#[derive(Clone)]
pub struct SshExec {
    handle: Arc<Handle<Checker>>,
    fingerprint: String,
}

impl std::fmt::Debug for SshExec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshExec")
            .field("fingerprint", &self.fingerprint)
            .finish_non_exhaustive()
    }
}

/// Connects and authenticates. An expected host key that does not match aborts before the
/// login ([`EngineError::HostKeyMismatch`]).
pub async fn connect(info: &SshTunnelInfo) -> Result<SshExec> {
    let (handle, fingerprint) = tokio::time::timeout(CONNECT_TIMEOUT, connect_ssh(info))
        .await
        .map_err(|_| {
            EngineError::Timeout(format!(
                "ssh to {}:{} not established after {}s",
                info.host,
                info.port,
                CONNECT_TIMEOUT.as_secs()
            ))
        })??;
    Ok(SshExec {
        handle: Arc::new(handle),
        fingerprint,
    })
}

impl SshExec {
    /// The SHA-256 fingerprint of the host key (`SHA256:…`).
    #[must_use]
    pub fn host_key_fingerprint(&self) -> &str {
        &self.fingerprint
    }

    /// The session was closed by either side.
    #[must_use]
    pub fn is_closed(&self) -> bool {
        self.handle.is_closed()
    }

    /// Runs `request` and waits for its exit status, its timeout or `cancel`.
    pub async fn run(
        &self,
        request: &ExecRequest,
        limits: &ExecLimits,
        cancel: &CancellationToken,
    ) -> Result<ExecOutput> {
        let line = command_line(request)?;
        tokio::select! {
            () = cancel.cancelled() => Err(EngineError::Cancelled),
            out = tokio::time::timeout(limits.timeout, self.run_line(&line, limits.max_output)) => {
                out.map_err(|_| EngineError::Timeout(format!(
                    "{} did not finish after {}s",
                    request.program,
                    limits.timeout.as_secs()
                )))?
            }
        }
    }

    async fn run_line(&self, line: &str, max_output: usize) -> Result<ExecOutput> {
        let mut channel = self
            .handle
            .channel_open_session()
            .await
            .map_err(map_ssh_err)?;
        channel.exec(true, line).await.map_err(map_ssh_err)?;
        let mut out = ExecOutput::default();
        while let Some(msg) = channel.wait().await {
            match msg {
                ChannelMsg::Data { data } => {
                    if push_capped(&mut out.stdout, &data, max_output) {
                        out.truncated = true;
                        break;
                    }
                }
                ChannelMsg::ExtendedData { data, .. } => {
                    push_capped(&mut out.stderr, &data, MAX_STDERR);
                }
                ChannelMsg::ExitStatus { exit_status } => {
                    out.status = i32::try_from(exit_status).ok();
                }
                // The server refused the `exec` request (an `internal-sftp` login).
                ChannelMsg::Failure => {
                    let _ = channel.close().await;
                    return Err(EngineError::PermissionDenied(EXEC_REFUSED.to_owned()));
                }
                ChannelMsg::Close => break,
                _ => {}
            }
        }
        let _ = channel.close().await;
        if out.status.is_none() && !out.truncated {
            return Err(EngineError::Network(
                "ssh: the exec channel closed without an exit status".to_owned(),
            ));
        }
        Ok(out)
    }

    /// Ends the session (best effort).
    pub async fn close(&self) {
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "en")
            .await;
    }
}
