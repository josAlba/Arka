//! A shell on a server over SSH (`russh`): `pty-req` + `shell` (or `exec` of the login shell
//! in a working directory), the same login as SFTP and the same host-key check, but **only to
//! a trusted key**: a terminal never trusts a key on first use (SDD §16), the user confirms it
//! when testing the access.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use russh::ChannelMsg;
use russh::client::{Handle, Msg};
use russh::{ChannelReadHalf, ChannelWriteHalf};
use tokio::sync::{Mutex, mpsc};

use super::{EVENT_BUFFER, Inner, OpenedPty, PtyEvent, PtySession, PtySize, TERM, check_cwd};
use crate::common::{EngineError, Result};
use crate::ssh_tunnel::{Checker, SshTunnelInfo, connect_ssh, map_ssh_err};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long the server has to accept the PTY and the shell.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

/// Where and how to open the shell. `Debug` (of the login) does not show secrets.
#[derive(Debug, Clone)]
pub struct SshPtyInfo {
    /// The SSH login (the one of the SFTP access). `expected_host_key` is required.
    pub login: SshTunnelInfo,
    /// Folder to open the shell in (`None`: the user's home).
    pub cwd: Option<String>,
    pub size: PtySize,
}

/// `cd -- '<cwd>' || true; exec "$SHELL" -l`: the login shell of the user in `cwd` (the path
/// is single-quoted; quotes inside it are closed, escaped and reopened).
pub(crate) fn shell_in(cwd: &str) -> String {
    let quoted = cwd.replace('\'', r"'\''");
    format!("cd -- '{quoted}' || true; exec \"$SHELL\" -l")
}

/// Opens a shell on the server. Fails with [`EngineError::HostKeyMismatch`] if the key
/// changed, and with [`EngineError::PermissionDenied`] if it was never confirmed.
pub async fn open(info: &SshPtyInfo) -> Result<OpenedPty> {
    if info.login.expected_host_key.is_none() {
        return Err(EngineError::PermissionDenied(format!(
            "the SSH host key of {} was never confirmed: test the access first",
            info.login.host
        )));
    }
    if let Some(cwd) = &info.cwd {
        check_cwd(cwd)?;
    }
    let (handle, _fingerprint) = tokio::time::timeout(CONNECT_TIMEOUT, connect_ssh(&info.login))
        .await
        .map_err(|_| {
            EngineError::Timeout(format!(
                "terminal: ssh to {}:{} not established after {}s",
                info.login.host,
                info.login.port,
                CONNECT_TIMEOUT.as_secs()
            ))
        })??;
    let handle = Arc::new(handle);
    match tokio::time::timeout(REQUEST_TIMEOUT, start_shell(&handle, info)).await {
        Ok(Ok((read, write, early))) => {
            let (tx, rx) = mpsc::channel(EVENT_BUFFER);
            let closed = Arc::new(AtomicBool::new(false));
            tokio::spawn(pump(
                read,
                early,
                tx,
                Arc::clone(&handle),
                Arc::clone(&closed),
                info.login.host.clone(),
            ));
            tracing::info!(host = %info.login.host, cols = info.size.cols, rows = info.size.rows, "ssh terminal opened");
            let control = SshControl {
                write: Mutex::new(write),
                handle,
                closed,
            };
            Ok((PtySession::new(Inner::Ssh(control)), rx))
        }
        Ok(Err(e)) => {
            disconnect(&handle).await;
            Err(e)
        }
        Err(_) => {
            disconnect(&handle).await;
            Err(EngineError::Timeout(
                "terminal: the server did not start the shell".to_owned(),
            ))
        }
    }
}

type Halves = (ChannelReadHalf, ChannelWriteHalf<Msg>, Vec<Vec<u8>>);

async fn start_shell(handle: &Handle<Checker>, info: &SshPtyInfo) -> Result<Halves> {
    let mut channel = handle
        .channel_open_session()
        .await
        .map_err(map_terminal_err)?;
    let size = info.size.clamped();
    channel
        .request_pty(
            true,
            TERM,
            u32::from(size.cols),
            u32::from(size.rows),
            0,
            0,
            &[],
        )
        .await
        .map_err(map_terminal_err)?;
    let mut early = Vec::new();
    expect_success(
        &mut channel,
        &mut early,
        "the server refused the terminal (pty-req)",
    )
    .await?;
    // Most servers ignore it (`AcceptEnv`): no reply is asked for.
    let _ = channel.set_env(false, "COLORTERM", "truecolor").await;
    match &info.cwd {
        Some(cwd) => channel.exec(true, shell_in(cwd)).await,
        None => channel.request_shell(true).await,
    }
    .map_err(map_terminal_err)?;
    expect_success(
        &mut channel,
        &mut early,
        "the server refused to start a shell",
    )
    .await?;
    let (read, write) = channel.split();
    Ok((read, write, early))
}

/// Waits for the reply to a request (output that arrives first is kept).
async fn expect_success(
    channel: &mut russh::Channel<Msg>,
    early: &mut Vec<Vec<u8>>,
    refused: &str,
) -> Result<()> {
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(()),
            Some(ChannelMsg::Failure) => {
                return Err(EngineError::PermissionDenied(format!(
                    "terminal: {refused}"
                )));
            }
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                early.push(data.to_vec());
            }
            Some(ChannelMsg::Eof | ChannelMsg::Close) | None => {
                return Err(EngineError::Network(
                    "terminal: the server closed the session".to_owned(),
                ));
            }
            Some(_) => {}
        }
    }
}

/// Reads the channel until it ends and reports why.
async fn pump(
    mut read: ChannelReadHalf,
    early: Vec<Vec<u8>>,
    tx: mpsc::Sender<PtyEvent>,
    handle: Arc<Handle<Checker>>,
    closed: Arc<AtomicBool>,
    host: String,
) {
    for chunk in early {
        if tx.send(PtyEvent::Output(chunk)).await.is_err() {
            break;
        }
    }
    let mut code: Option<i32> = None;
    let mut ended = false;
    let mut reader_gone = false;
    loop {
        match read.wait().await {
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                if tx.send(PtyEvent::Output(data.to_vec())).await.is_err() {
                    reader_gone = true;
                    break;
                }
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => {
                code = Some(i32::try_from(exit_status).unwrap_or(i32::MAX));
                ended = true;
            }
            Some(ChannelMsg::ExitSignal { .. }) => ended = true,
            Some(ChannelMsg::Close) => {
                ended = true;
                break;
            }
            Some(_) => {}
            None => break,
        }
    }
    let event = if ended || closed.load(Ordering::SeqCst) || reader_gone {
        tracing::info!(%host, ?code, "ssh terminal ended");
        PtyEvent::Exited { code }
    } else {
        tracing::warn!(%host, "ssh terminal: connection lost");
        PtyEvent::Lost {
            reason: format!("the connection to {host} was lost"),
        }
    };
    // Writes from now on fail instead of going nowhere.
    closed.store(true, Ordering::SeqCst);
    let _ = tx.send(event).await;
    disconnect(&handle).await;
}

async fn disconnect(handle: &Handle<Checker>) {
    let _ = handle
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
}

fn map_terminal_err(err: russh::Error) -> EngineError {
    match err {
        russh::Error::ChannelOpenFailure(reason) => EngineError::PermissionDenied(format!(
            "terminal: the server refused a session channel ({reason:?})"
        )),
        other => map_ssh_err(other),
    }
}

/// The write side of an SSH session.
pub(crate) struct SshControl {
    /// One write at a time: keys arrive in order.
    write: Mutex<ChannelWriteHalf<Msg>>,
    handle: Arc<Handle<Checker>>,
    closed: Arc<AtomicBool>,
}

impl SshControl {
    fn ensure_open(&self) -> Result<()> {
        if self.closed.load(Ordering::SeqCst) || self.handle.is_closed() {
            return Err(EngineError::Network(
                "terminal: the session is closed".to_owned(),
            ));
        }
        Ok(())
    }

    pub(crate) async fn write(&self, data: &[u8]) -> Result<()> {
        self.ensure_open()?;
        self.write
            .lock()
            .await
            .data(data)
            .await
            .map_err(map_terminal_err)
    }

    pub(crate) async fn resize(&self, size: PtySize) -> Result<()> {
        self.ensure_open()?;
        self.write
            .lock()
            .await
            .window_change(u32::from(size.cols), u32::from(size.rows), 0, 0)
            .await
            .map_err(map_terminal_err)
    }

    pub(crate) async fn close(&self) {
        if self.closed.swap(true, Ordering::SeqCst) {
            return;
        }
        {
            let write = self.write.lock().await;
            let _ = write.eof().await;
            let _ = write.close().await;
        }
        disconnect(&self.handle).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sftp::SftpAuth;

    #[test]
    fn the_working_directory_is_single_quoted() {
        assert_eq!(
            shell_in("/var/www/shop"),
            "cd -- '/var/www/shop' || true; exec \"$SHELL\" -l"
        );
        assert_eq!(
            shell_in("/srv/it's"),
            "cd -- '/srv/it'\\''s' || true; exec \"$SHELL\" -l"
        );
        assert_eq!(
            shell_in("/tmp/$(reboot)"),
            "cd -- '/tmp/$(reboot)' || true; exec \"$SHELL\" -l"
        );
    }

    #[tokio::test]
    async fn an_unconfirmed_host_key_is_refused_before_connecting() {
        let info = SshPtyInfo {
            login: SshTunnelInfo {
                // Never reached: the check comes first.
                host: "192.0.2.1".into(),
                port: 22,
                user: "u".into(),
                auth: SftpAuth::Password(secrecy::SecretString::from("p")),
                expected_host_key: None,
                jump: None,
            },
            cwd: None,
            size: PtySize { cols: 80, rows: 24 },
        };
        let err = open(&info).await.err();
        assert!(
            matches!(err, Some(EngineError::PermissionDenied(_))),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn a_cwd_with_control_characters_is_refused() {
        let info = SshPtyInfo {
            login: SshTunnelInfo {
                host: "192.0.2.1".into(),
                port: 22,
                user: "u".into(),
                auth: SftpAuth::Password(secrecy::SecretString::from("p")),
                expected_host_key: Some("SHA256:abc".into()),
                jump: None,
            },
            cwd: Some("/tmp\nreboot".into()),
            size: PtySize { cols: 80, rows: 24 },
        };
        let err = open(&info).await.err();
        assert!(matches!(err, Some(EngineError::InvalidInput(_))), "{err:?}");
    }
}
