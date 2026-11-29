//! Commands on this computer: the program runs directly, without a shell.

use std::process::Stdio;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use super::{ExecLimits, ExecOutput, ExecRequest, MAX_STDERR, push_capped, validate};
use crate::common::{CancellationToken, EngineError, Result};

/// Runs `request` on this computer and waits for it, its timeout or `cancel` (the process
/// is killed in both cases).
pub async fn run_local(
    request: &ExecRequest,
    limits: &ExecLimits,
    cancel: &CancellationToken,
) -> Result<ExecOutput> {
    validate(request)?;
    let mut command = Command::new(&request.program);
    command
        .args(&request.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if let Some(cwd) = &request.cwd {
        command.current_dir(native(cwd));
    }
    for (k, v) in &request.env {
        command.env(k, v);
    }
    let mut child = command.spawn().map_err(|e| {
        if e.kind() == std::io::ErrorKind::NotFound {
            EngineError::NotFound(format!("{}: command not found", request.program))
        } else {
            EngineError::from_io(&e, &request.program)
        }
    })?;
    let mut stdout = child
        .stdout
        .take()
        .ok_or_else(|| EngineError::Internal("exec: no stdout".to_owned()))?;
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| EngineError::Internal("exec: no stderr".to_owned()))?;
    let max = limits.max_output;
    let work = async {
        let mut out = ExecOutput::default();
        let mut chunk = vec![0u8; 64 * 1024];
        let mut err_chunk = vec![0u8; 8 * 1024];
        let (mut out_open, mut err_open) = (true, true);
        while out_open || err_open {
            tokio::select! {
                n = stdout.read(&mut chunk), if out_open => {
                    let n = n.map_err(|e| EngineError::from_io(&e, "stdout"))?;
                    if n == 0 {
                        out_open = false;
                    } else if push_capped(&mut out.stdout, chunk.get(..n).unwrap_or_default(), max) {
                        out.truncated = true;
                        break;
                    }
                }
                n = stderr.read(&mut err_chunk), if err_open => {
                    let n = n.map_err(|e| EngineError::from_io(&e, "stderr"))?;
                    if n == 0 {
                        err_open = false;
                    } else {
                        push_capped(&mut out.stderr, err_chunk.get(..n).unwrap_or_default(), MAX_STDERR);
                    }
                }
            }
        }
        if out.truncated {
            let _ = child.start_kill();
        }
        let status = child
            .wait()
            .await
            .map_err(|e| EngineError::from_io(&e, &request.program))?;
        out.status = status.code();
        Ok::<_, EngineError>(out)
    };
    tokio::select! {
        () = cancel.cancelled() => Err(EngineError::Cancelled),
        out = tokio::time::timeout(limits.timeout, work) => out.map_err(|_| {
            EngineError::Timeout(format!(
                "{} did not finish after {}s",
                request.program,
                limits.timeout.as_secs()
            ))
        })?,
    }
}

/// `/C:/Users/ana` (the POSIX form of a drive path) → `C:/Users/ana`. Any other path is
/// kept as is.
pub(crate) fn native(path: &str) -> String {
    match path.as_bytes() {
        [b'/', l, b':', ..] if l.is_ascii_alphabetic() => path.get(1..).unwrap_or(path).to_owned(),
        _ => path.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn runs_without_a_shell() {
        let cancel = CancellationToken::new();
        // A shell would expand `$HOME` and run the second command.
        let out = run_local(
            &ExecRequest::new("echo", ["$HOME; echo injected"]),
            &ExecLimits::default(),
            &cancel,
        )
        .await
        .unwrap();
        assert!(out.success());
        assert_eq!(out.stdout_text().trim(), "$HOME; echo injected");
    }

    #[tokio::test]
    async fn the_fixed_environment_and_the_folder_apply() {
        let dir = tempfile::tempdir().unwrap();
        let cancel = CancellationToken::new();
        let out = run_local(
            &ExecRequest::new("env", [""; 0]).in_dir(dir.path().to_string_lossy()),
            &ExecLimits::default(),
            &cancel,
        )
        .await
        .unwrap();
        let text = out.stdout_text();
        assert!(text.contains("GIT_TERMINAL_PROMPT=0"), "{text}");
        assert!(text.contains("GIT_PAGER=cat"));
        assert!(text.contains("LC_ALL=C"));
    }

    #[tokio::test]
    async fn limits_cancel_and_missing_programs() {
        let cancel = CancellationToken::new();
        let slow = run_local(
            &ExecRequest::new("sleep", ["5"]),
            &ExecLimits {
                timeout: Duration::from_millis(200),
                ..ExecLimits::default()
            },
            &cancel,
        )
        .await;
        assert!(matches!(slow, Err(EngineError::Timeout(_))), "{slow:?}");
        let big = run_local(
            &ExecRequest::new("yes", [""; 0]),
            &ExecLimits {
                max_output: 1000,
                ..ExecLimits::default()
            },
            &cancel,
        )
        .await
        .unwrap();
        assert!(big.truncated);
        assert_eq!(big.stdout.len(), 1000);
        let missing = run_local(
            &ExecRequest::new("arka-no-such-program", [""; 0]),
            &ExecLimits::default(),
            &cancel,
        )
        .await;
        assert!(matches!(missing, Err(EngineError::NotFound(_))));
        cancel.cancel();
        let cancelled = run_local(
            &ExecRequest::new("sleep", ["5"]),
            &ExecLimits::default(),
            &cancel,
        )
        .await;
        assert!(matches!(cancelled, Err(EngineError::Cancelled)));
        let failed = run_local(
            &ExecRequest::new("false", [""; 0]),
            &ExecLimits::default(),
            &CancellationToken::new(),
        )
        .await
        .unwrap();
        assert_eq!(failed.status, Some(1));
    }
}
