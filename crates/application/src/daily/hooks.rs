//! Runs the scripts before and after a copy (SDD §10.12) through [`RemoteCommand`]: SSH exec
//! on the server, or a process on this computer for the `Local` access. Never a shell: the
//! program and its arguments travel apart.

use std::sync::Arc;
use std::time::{Duration, Instant};

use arka_domain::DomainError;
use arka_domain::shared::ServerId;
use arka_domain::tasks::{BackupOptions, HookCommand, HookVariables, hook_access};
use tokio_util::sync::CancellationToken;

use crate::error::AppError;
use crate::ports::{ConnectorErrorKind, SecretStore, ServerRepository, TransferContext};
use crate::source_control::ports::{ExecLimits, RemoteCommands};
use crate::support::{load_server, resolve_access};

/// What one hook did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HookRun {
    /// `None`: it did not start, timed out or was killed.
    pub exit_code: Option<i32>,
    /// stdout then stderr, as text, at most [`HookCommand::MAX_OUTPUT`] bytes.
    pub output: String,
    pub truncated: bool,
    pub timed_out: bool,
    pub duration: Duration,
    /// Why it could not run (no access, connection refused…), in English for the log.
    pub error: Option<String>,
}

impl HookRun {
    /// Exit code 0.
    #[must_use]
    pub const fn succeeded(&self) -> bool {
        matches!(self.exit_code, Some(0)) && self.error.is_none() && !self.timed_out
    }

    /// One line for the run log: "exit 0 in 1.2 s", "timed out after 60 s"…
    #[must_use]
    pub fn summary(&self) -> String {
        let secs = self.duration.as_secs_f64();
        if self.timed_out {
            return format!("timed out after {secs:.1} s");
        }
        if let Some(error) = &self.error {
            return format!("could not run: {error}");
        }
        match self.exit_code {
            Some(code) => format!("exit {code} in {secs:.1} s"),
            None => format!("killed after {secs:.1} s"),
        }
    }

    fn failed(error: impl Into<String>, started: Instant) -> Self {
        Self {
            exit_code: None,
            output: String::new(),
            truncated: false,
            timed_out: false,
            duration: started.elapsed(),
            error: Some(error.into()),
        }
    }
}

/// Keeps the first `max` bytes of `bytes` as text (cut on a character boundary).
#[must_use]
pub fn cap_output(stdout: &[u8], stderr: &[u8], max: usize) -> (String, bool) {
    let mut all = Vec::with_capacity(stdout.len() + stderr.len() + 1);
    all.extend_from_slice(stdout);
    if !stderr.is_empty() {
        if !all.is_empty() && !all.ends_with(b"\n") {
            all.push(b'\n');
        }
        all.extend_from_slice(stderr);
    }
    let truncated = all.len() > max;
    all.truncate(max);
    let mut text = String::from_utf8_lossy(&all).into_owned();
    if truncated {
        // A cut multi-byte character becomes U+FFFD: drop it.
        while text.ends_with('\u{FFFD}') {
            text.pop();
        }
    }
    (text, truncated)
}

/// Runs hooks on the server of a plan.
#[derive(Clone)]
pub struct HookRunner {
    commands: RemoteCommands,
    servers: Arc<dyn ServerRepository>,
    secrets: Arc<dyn SecretStore>,
}

impl HookRunner {
    #[must_use]
    pub fn new(
        commands: RemoteCommands,
        servers: Arc<dyn ServerRepository>,
        secrets: Arc<dyn SecretStore>,
    ) -> Self {
        Self {
            commands,
            servers,
            secrets,
        }
    }

    /// Runs `hook` on `server` with its variables. Never fails: what went wrong is in the
    /// [`HookRun`]. `cancel` stops it (a cancelled copy still runs its "after" hook with a
    /// fresh token).
    pub async fn run(
        &self,
        server: ServerId,
        hook: &HookCommand,
        vars: &HookVariables,
        cancel: CancellationToken,
    ) -> HookRun {
        let started = Instant::now();
        match self.try_run(server, hook, vars, cancel, started).await {
            Ok(run) => run,
            Err(e) => HookRun::failed(e.to_string(), started),
        }
    }

    async fn try_run(
        &self,
        server_id: ServerId,
        hook: &HookCommand,
        vars: &HookVariables,
        cancel: CancellationToken,
        started: Instant,
    ) -> Result<HookRun, AppError> {
        let server = load_server(&*self.servers, server_id).await?;
        let kind = hook_access(&server).ok_or_else(|| {
            AppError::Validation(DomainError::InvalidValue {
                field: "hook_access",
                reason: "the server has no SSH (SFTP) or local access".into(),
            })
        })?;
        let executor = self.commands.for_access(kind).ok_or_else(|| {
            AppError::Unavailable(format!("no command runner for {}", kind.as_str()))
        })?;
        let config = server
            .effective_access(kind)
            .ok_or(DomainError::AccessNotFound(kind.as_str()))?;
        let conn = resolve_access(
            &*self.secrets,
            server.id(),
            server.host(),
            &config,
            BackupOptions::default().connect_timeout(),
        )
        .await?;
        let limits = ExecLimits {
            timeout: hook.timeout(),
            max_output: HookCommand::MAX_OUTPUT,
        };
        let args = hook.expand(vars);
        let ctx = TransferContext::detached(cancel);
        // The runner enforces the timeout (and kills the process).
        let outcome = executor
            .run(&conn, None, hook.program(), &args, &limits, &ctx)
            .await;
        Ok(match outcome {
            Ok(out) => {
                let (output, truncated) =
                    cap_output(&out.stdout, &out.stderr, HookCommand::MAX_OUTPUT);
                HookRun {
                    exit_code: out.status,
                    output,
                    truncated: truncated || out.truncated,
                    timed_out: out.status.is_none() && started.elapsed() >= hook.timeout(),
                    duration: started.elapsed(),
                    error: None,
                }
            }
            // Only the script's own time limit is a timeout of the script; a connection that
            // could not be opened in time is a failure to run it.
            Err(e)
                if e.kind == ConnectorErrorKind::Timeout && started.elapsed() >= hook.timeout() =>
            {
                HookRun {
                    exit_code: None,
                    output: String::new(),
                    truncated: false,
                    timed_out: true,
                    duration: started.elapsed(),
                    error: None,
                }
            }
            Err(e) => HookRun::failed(e.message, started),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_is_capped_on_a_character_boundary() {
        let (text, truncated) = cap_output(b"hola\n", b"error", 100);
        assert_eq!(text, "hola\nerror");
        assert!(!truncated);
        let (text, truncated) = cap_output("ñññ".as_bytes(), b"", 3);
        assert_eq!(text, "ñ");
        assert!(truncated);
        let big = vec![b'x'; HookCommand::MAX_OUTPUT + 10];
        let (text, truncated) = cap_output(&big, b"", HookCommand::MAX_OUTPUT);
        assert_eq!(text.len(), HookCommand::MAX_OUTPUT);
        assert!(truncated);
    }

    #[test]
    fn summaries() {
        let run = |exit_code, timed_out, error: Option<&str>| HookRun {
            exit_code,
            output: String::new(),
            truncated: false,
            timed_out,
            duration: Duration::from_millis(1500),
            error: error.map(str::to_owned),
        };
        assert!(run(Some(0), false, None).succeeded());
        assert_eq!(run(Some(0), false, None).summary(), "exit 0 in 1.5 s");
        assert!(!run(Some(2), false, None).succeeded());
        assert_eq!(run(None, true, None).summary(), "timed out after 1.5 s");
        assert!(
            run(None, false, Some("no access"))
                .summary()
                .contains("no access")
        );
    }
}
