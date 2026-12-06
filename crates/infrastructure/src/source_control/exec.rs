//! `RemoteCommand` adapters (SDD §11.6): SSH exec with the login of the SFTP access (cached
//! sessions, TOFU host key required) and processes on this computer. Neither goes through a
//! command line built by a caller (`arka_engines::ssh_exec`).

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_application::ports::{
    ConnectorError, ConnectorErrorKind, ResolvedAccess, TransferContext,
};
use arka_application::source_control::ports::{ExecLimits, ExecOutput, RemoteCommand};
use arka_domain::inventory::AccessKind;
use arka_domain::shared::ServerId;
use arka_domain::tasks::RemotePath;
use arka_engines::ssh_exec::{self, EXEC_REFUSED, ExecRequest, SshExec};
use arka_engines::ssh_tunnel::SshTunnelInfo;
use async_trait::async_trait;

use crate::connectors::{HostKeyPolicy, conn_info, map_engine_error};

fn request(cwd: Option<&RemotePath>, program: &str, args: &[String]) -> ExecRequest {
    let mut request = ExecRequest::new(program, args.iter().cloned());
    if let Some(cwd) = cwd {
        request = request.in_dir(cwd.as_str());
    }
    request
}

const fn limits(l: &ExecLimits) -> ssh_exec::ExecLimits {
    ssh_exec::ExecLimits {
        timeout: l.timeout,
        max_output: l.max_output,
    }
}

fn output(o: ssh_exec::ExecOutput) -> ExecOutput {
    ExecOutput {
        status: o.status,
        stdout: o.stdout,
        stderr: o.stderr,
        truncated: o.truncated,
    }
}

/// An engine error of a run; a refused `exec` is `Unsupported` (the access cannot run
/// commands).
fn run_error(error: arka_engines::EngineError) -> ConnectorError {
    match &error {
        arka_engines::EngineError::PermissionDenied(m) if m == EXEC_REFUSED => {
            ConnectorError::new(ConnectorErrorKind::Unsupported, m.clone())
        }
        _ => map_engine_error(error),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SessionKey {
    server: ServerId,
    host: String,
    port: u16,
    user: String,
    host_key: Option<String>,
    /// The bastion (host, port and its key), so a change of bastion opens a new session.
    jump: Option<(String, u16, Option<String>)>,
}

struct Session {
    exec: SshExec,
    last_used: Instant,
}

/// `exec` over SSH with the credentials and the trusted host key of the SFTP access.
pub struct SshRemoteCommand {
    sessions: Mutex<HashMap<SessionKey, Session>>,
    idle_timeout: Duration,
}

impl Default for SshRemoteCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for SshRemoteCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SshRemoteCommand").finish_non_exhaustive()
    }
}

impl SshRemoteCommand {
    /// Idle sessions older than this are reconnected.
    pub const IDLE_TIMEOUT: Duration = Duration::from_secs(120);

    #[must_use]
    pub fn new() -> Self {
        Self {
            sessions: Mutex::new(HashMap::new()),
            idle_timeout: Self::IDLE_TIMEOUT,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<SessionKey, Session>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn session(
        &self,
        conn: &ResolvedAccess,
    ) -> Result<(SessionKey, SshExec), ConnectorError> {
        let info = conn_info(conn, HostKeyPolicy::RequireTrusted)?;
        let key = SessionKey {
            server: conn.server_id,
            host: info.host.clone(),
            port: info.port,
            user: info.user.clone(),
            host_key: info.expected_host_key.clone(),
            jump: info
                .jump
                .as_ref()
                .map(|j| (j.host.clone(), j.port, j.expected_host_key.clone())),
        };
        {
            let mut sessions = self.lock();
            let now = Instant::now();
            sessions.retain(|_, s| {
                now.duration_since(s.last_used) < self.idle_timeout && !s.exec.is_closed()
            });
            if let Some(session) = sessions.get_mut(&key) {
                session.last_used = now;
                return Ok((key, session.exec.clone()));
            }
        }
        let tunnel = SshTunnelInfo {
            host: info.host,
            port: info.port,
            user: info.user,
            auth: info.auth,
            expected_host_key: info.expected_host_key,
            jump: info.jump.map(Box::new),
        };
        let exec = ssh_exec::connect(&tunnel).await.map_err(map_engine_error)?;
        self.lock().insert(
            key.clone(),
            Session {
                exec: exec.clone(),
                last_used: Instant::now(),
            },
        );
        Ok((key, exec))
    }

    /// Closes every cached session (application shutdown).
    pub async fn close_all(&self) {
        let sessions: Vec<Session> = self.lock().drain().map(|(_, s)| s).collect();
        for session in sessions {
            session.exec.close().await;
        }
    }
}

#[async_trait]
impl RemoteCommand for SshRemoteCommand {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Sftp
    }

    async fn run(
        &self,
        conn: &ResolvedAccess,
        cwd: Option<&RemotePath>,
        program: &str,
        args: &[String],
        limits_: &ExecLimits,
        ctx: &TransferContext,
    ) -> Result<ExecOutput, ConnectorError> {
        let request = request(cwd, program, args);
        let (key, exec) = self.session(conn).await?;
        match exec.run(&request, &limits(limits_), &ctx.cancel).await {
            Ok(out) => Ok(output(out)),
            // A cached session that broke: reconnect once.
            Err(arka_engines::EngineError::Network(_)) => {
                self.lock().remove(&key);
                let (_, exec) = self.session(conn).await?;
                exec.run(&request, &limits(limits_), &ctx.cancel)
                    .await
                    .map(output)
                    .map_err(run_error)
            }
            Err(e) => Err(run_error(e)),
        }
    }
}

/// Processes on this computer (the server *Este Mac*): no shell.
#[derive(Debug, Clone, Copy, Default)]
pub struct LocalRemoteCommand;

#[async_trait]
impl RemoteCommand for LocalRemoteCommand {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Local
    }

    async fn run(
        &self,
        _conn: &ResolvedAccess,
        cwd: Option<&RemotePath>,
        program: &str,
        args: &[String],
        limits_: &ExecLimits,
        ctx: &TransferContext,
    ) -> Result<ExecOutput, ConnectorError> {
        ssh_exec::run_local(&request(cwd, program, args), &limits(limits_), &ctx.cancel)
            .await
            .map(output)
            .map_err(run_error)
    }
}
