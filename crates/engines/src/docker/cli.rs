//! The fallback when the server does not forward sockets: `docker … --format json` over an
//! `exec` channel of the same SSH connection. Only the command lines of the allowlist run.

use russh::ChannelMsg;
use russh::client::Handle;

use tokio_util::sync::CancellationToken;

use super::allowlist::ActionCli;
use super::{CliCommand, LogChunk, MAX_BODY, REQUEST_TIMEOUT, no_daemon, socket_denied};
use crate::common::{EngineError, Result};
use crate::ssh_tunnel::Checker;

async fn run_once(handle: &Handle<Checker>, line: &str) -> Result<Vec<u8>> {
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(crate::ssh_tunnel::map_ssh_err)?;
    channel
        .exec(true, line)
        .await
        .map_err(crate::ssh_tunnel::map_ssh_err)?;
    let mut out = Vec::new();
    let mut err = Vec::new();
    let mut status = None;
    while let Some(msg) = channel.wait().await {
        match msg {
            ChannelMsg::Data { data } => {
                if out.len() + data.len() > MAX_BODY {
                    return Err(EngineError::Protocol("docker: answer too large".to_owned()));
                }
                out.extend_from_slice(&data);
            }
            ChannelMsg::ExtendedData { data, .. } if err.len() < 4096 => {
                err.extend_from_slice(&data);
            }
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    let _ = channel.close().await;
    finish(status, out, &err)
}

/// The result of a finished `docker …` (its exit status and stderr).
fn finish(status: Option<u32>, out: Vec<u8>, err: &[u8]) -> Result<Vec<u8>> {
    match status {
        Some(0) => Ok(out),
        Some(code) => {
            let stderr = String::from_utf8_lossy(err).trim().to_owned();
            let lower = stderr.to_ascii_lowercase();
            Err(
                if code == 127
                    || lower.contains("not found")
                        && lower.contains("docker")
                        && !lower.contains("container")
                {
                    EngineError::NotFound("docker: command not found on the server".to_owned())
                } else if lower.contains("permission denied") {
                    socket_denied("(docker CLI)")
                } else if lower.contains("cannot connect to the docker daemon")
                    || lower.contains("is the docker daemon running")
                {
                    no_daemon("(docker CLI)")
                } else if lower.contains("no such container") || lower.contains("no such object") {
                    EngineError::NotFound(format!("docker: {stderr}"))
                } else {
                    EngineError::Protocol(format!(
                        "docker CLI exited with {code}: {}",
                        stderr.chars().take(300).collect::<String>()
                    ))
                },
            )
        }
        None => Err(EngineError::Network(
            "docker: exec channel closed".to_owned(),
        )),
    }
}

/// Runs one allowlisted command.
pub(crate) async fn run(handle: &Handle<Checker>, command: &CliCommand) -> Result<Vec<u8>> {
    let line = command.command_line()?;
    if !CliCommand::is_allowed(&line) {
        return Err(EngineError::InvalidInput(format!(
            "docker: {line} is not on the read-only allowlist"
        )));
    }
    tokio::time::timeout(REQUEST_TIMEOUT, run_once(handle, &line))
        .await
        .map_err(|_| EngineError::Timeout("docker: CLI".to_owned()))?
}

/// Runs one action of the user (`docker start|stop|restart`), checked against the actions
/// list.
pub(crate) async fn run_action(handle: &Handle<Checker>, command: &ActionCli) -> Result<()> {
    let line = command.command_line()?;
    if !ActionCli::is_allowed(&line) || matches!(command, ActionCli::Logs(..)) {
        return Err(EngineError::InvalidInput(format!(
            "docker: {line} is not on the actions allowlist"
        )));
    }
    tokio::time::timeout(super::api::ACTION_TIMEOUT, run_once(handle, &line))
        .await
        .map_err(|_| EngineError::Timeout("docker: CLI action".to_owned()))?
        .map(drop)
}

/// Streams `docker logs …` (stdout and stderr) to `sink` until it ends, `cancel` fires or
/// the receiver goes away.
pub(crate) async fn stream_logs(
    handle: &Handle<Checker>,
    command: &ActionCli,
    sink: &tokio::sync::mpsc::Sender<LogChunk>,
    cancel: &CancellationToken,
) -> Result<()> {
    let line = command.command_line()?;
    if !ActionCli::is_allowed(&line) || !matches!(command, ActionCli::Logs(..)) {
        return Err(EngineError::InvalidInput(format!(
            "docker: {line} is not on the actions allowlist"
        )));
    }
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(crate::ssh_tunnel::map_ssh_err)?;
    channel
        .exec(true, line.as_str())
        .await
        .map_err(crate::ssh_tunnel::map_ssh_err)?;
    let mut err = Vec::new();
    let mut status = None;
    loop {
        let msg = tokio::select! {
            () = cancel.cancelled() => break,
            m = channel.wait() => m,
        };
        let Some(msg) = msg else { break };
        match msg {
            ChannelMsg::Data { data } => {
                if sink
                    .send(LogChunk {
                        stderr: false,
                        data: data.to_vec(),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            ChannelMsg::ExtendedData { data, .. } => {
                if err.len() < 4096 {
                    err.extend_from_slice(&data);
                }
                if sink
                    .send(LogChunk {
                        stderr: true,
                        data: data.to_vec(),
                    })
                    .await
                    .is_err()
                {
                    break;
                }
            }
            ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
            ChannelMsg::Close => break,
            _ => {}
        }
    }
    let _ = channel.close().await;
    match status {
        None | Some(0) => Ok(()),
        s => finish(s, Vec::new(), &err).map(drop),
    }
}
