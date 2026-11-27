//! A shell on this computer (`portable-pty`): the user's login shell on macOS and Linux, and
//! PowerShell over ConPTY on Windows. Used by the "Este Mac" server (an access `Local`).
//!
//! The PTY is blocking: one thread reads it and another waits for the shell; a small task
//! merges both into the [`PtyEvent`]s of the session.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex as StdMutex, PoisonError};
use std::time::Duration;

use portable_pty::{ChildKiller, CommandBuilder, MasterPty, native_pty_system};
use tokio::sync::{Mutex, mpsc, oneshot};

use super::{EVENT_BUFFER, Inner, OpenedPty, PtyEvent, PtySession, PtySize, READ_CHUNK, TERM};
use crate::common::{EngineError, Result};

/// Output that arrives after the shell exited is still shown for this long (a last prompt,
/// a background job's last line).
const DRAIN_AFTER_EXIT: Duration = Duration::from_millis(400);

/// What to run. `program: None` = the login shell of the user (PowerShell on Windows).
#[derive(Debug, Clone, Default)]
pub struct LocalPtyInfo {
    pub program: Option<Vec<String>>,
    /// Folder to open the shell in (`None` or a missing folder: the home folder).
    pub cwd: Option<PathBuf>,
    pub size: Option<PtySize>,
}

/// The program of a local terminal: the default login shell, or PowerShell on Windows
/// (`pwsh` if it is installed, else Windows PowerShell).
fn command_for(info: &LocalPtyInfo) -> CommandBuilder {
    let mut cmd = match &info.program {
        Some(argv) if !argv.is_empty() => {
            let mut cmd = CommandBuilder::new(&argv[0]);
            cmd.args(&argv[1..]);
            cmd
        }
        _ => default_shell(),
    };
    if let Some(cwd) = &info.cwd {
        cmd.cwd(cwd);
    } else if let Some(home) = home_dir() {
        cmd.cwd(home);
    }
    cmd.env("TERM", TERM);
    cmd.env("COLORTERM", "truecolor");
    // An app opened from the Finder has no locale: the shell would not speak UTF-8.
    if cfg!(target_os = "macos") && std::env::var_os("LANG").is_none() {
        cmd.env("LANG", "en_US.UTF-8");
    }
    cmd
}

#[cfg(not(windows))]
fn default_shell() -> CommandBuilder {
    CommandBuilder::new_default_prog()
}

#[cfg(windows)]
fn default_shell() -> CommandBuilder {
    let pwsh = std::env::var_os("PATH")
        .is_some_and(|path| std::env::split_paths(&path).any(|dir| dir.join("pwsh.exe").is_file()));
    let mut cmd = CommandBuilder::new(if pwsh { "pwsh.exe" } else { "powershell.exe" });
    cmd.arg("-NoLogo");
    cmd
}

fn home_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let var = "USERPROFILE";
    #[cfg(not(windows))]
    let var = "HOME";
    std::env::var_os(var).map(PathBuf::from)
}

fn pty_error(context: &str, err: &impl std::fmt::Display) -> EngineError {
    EngineError::Io(format!("terminal: {context}: {err}"))
}

/// Opens a local shell.
pub async fn open(info: &LocalPtyInfo) -> Result<OpenedPty> {
    if let Some(cwd) = &info.cwd {
        super::check_cwd(&cwd.to_string_lossy())?;
    }
    let info = info.clone();
    tokio::task::spawn_blocking(move || spawn(&info))
        .await
        .map_err(|e| EngineError::Internal(format!("terminal: {e}")))?
}

fn spawn(info: &LocalPtyInfo) -> Result<OpenedPty> {
    let size = info
        .size
        .unwrap_or(PtySize { cols: 80, rows: 24 })
        .clamped();
    let pair = native_pty_system()
        .openpty(portable_pty::PtySize {
            rows: size.rows,
            cols: size.cols,
            pixel_width: 0,
            pixel_height: 0,
        })
        .map_err(|e| pty_error("cannot open a pty", &e))?;
    let mut child = pair
        .slave
        .spawn_command(command_for(info))
        .map_err(|e| pty_error("cannot start the shell", &e))?;
    // The shell keeps its own copy: ours would keep the reader open after it exits.
    drop(pair.slave);
    let reader = pair
        .master
        .try_clone_reader()
        .map_err(|e| pty_error("cannot read the pty", &e))?;
    let writer = pair
        .master
        .take_writer()
        .map_err(|e| pty_error("cannot write to the pty", &e))?;
    let killer = child.clone_killer();
    let master: Shared<Option<Box<dyn MasterPty + Send>>> =
        Arc::new(StdMutex::new(Some(pair.master)));

    // The shell: its exit code.
    let (exit_tx, exit_rx) = oneshot::channel::<Option<i32>>();
    let waiter_master = Arc::clone(&master);
    std::thread::Builder::new()
        .name("arka-pty-wait".into())
        .spawn(move || {
            let code = child
                .wait()
                .ok()
                .map(|s| i32::try_from(s.exit_code()).unwrap_or(i32::MAX));
            // ConPTY only ends the output once the pseudo console is closed.
            if cfg!(windows) {
                lock(&waiter_master).take();
            }
            let _ = exit_tx.send(code);
        })
        .map_err(|e| pty_error("cannot wait for the shell", &e))?;

    // The output.
    let (raw_tx, raw_rx) = mpsc::channel::<Vec<u8>>(EVENT_BUFFER);
    std::thread::Builder::new()
        .name("arka-pty-read".into())
        .spawn(move || read_loop(reader, &raw_tx))
        .map_err(|e| pty_error("cannot read the pty", &e))?;

    let (tx, rx) = mpsc::channel(EVENT_BUFFER);
    tokio::runtime::Handle::try_current()
        .map_err(|e| EngineError::Internal(format!("terminal: no runtime: {e}")))?
        .spawn(merge(raw_rx, exit_rx, tx));
    tracing::info!(cols = size.cols, rows = size.rows, "local terminal opened");
    let control = LocalControl {
        writer: Arc::new(StdMutex::new(Some(writer))),
        order: Mutex::new(()),
        master,
        killer: StdMutex::new(killer),
    };
    Ok((PtySession::new(Inner::Local(control)), rx))
}

type Shared<T> = Arc<StdMutex<T>>;

fn lock<T>(m: &StdMutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn read_loop(mut reader: Box<dyn Read + Send>, tx: &mpsc::Sender<Vec<u8>>) {
    let mut buf = vec![0_u8; READ_CHUNK];
    loop {
        match reader.read(&mut buf) {
            // EOF, or EIO on Linux once the shell is gone.
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let chunk = buf.get(..n).unwrap_or_default().to_vec();
                if tx.blocking_send(chunk).is_err() {
                    break;
                }
            }
        }
    }
}

/// Forwards the output and ends with the exit of the shell (a local shell is never "lost").
async fn merge(
    mut raw: mpsc::Receiver<Vec<u8>>,
    mut exit: oneshot::Receiver<Option<i32>>,
    tx: mpsc::Sender<PtyEvent>,
) {
    let mut code: Option<Option<i32>> = None;
    let drain = tokio::time::sleep(Duration::from_secs(365 * 24 * 3600));
    tokio::pin!(drain);
    loop {
        tokio::select! {
            chunk = raw.recv() => match chunk {
                Some(chunk) => {
                    if tx.send(PtyEvent::Output(chunk)).await.is_err() {
                        break;
                    }
                }
                None => break,
            },
            c = &mut exit, if code.is_none() => {
                code = Some(c.unwrap_or(None));
                drain.as_mut().reset(tokio::time::Instant::now() + DRAIN_AFTER_EXIT);
            }
            () = &mut drain, if code.is_some() => break,
        }
    }
    let code = match code {
        Some(code) => code,
        None => tokio::time::timeout(Duration::from_secs(5), exit)
            .await
            .ok()
            .and_then(Result::ok)
            .flatten(),
    };
    tracing::info!(?code, "local terminal ended");
    let _ = tx.send(PtyEvent::Exited { code }).await;
}

/// The write side of a local session.
pub(crate) struct LocalControl {
    writer: Shared<Option<Box<dyn Write + Send>>>,
    /// One write at a time: keys arrive in order.
    order: Mutex<()>,
    master: Shared<Option<Box<dyn MasterPty + Send>>>,
    killer: StdMutex<Box<dyn ChildKiller + Send + Sync>>,
}

impl LocalControl {
    pub(crate) async fn write(&self, data: &[u8]) -> Result<()> {
        let _order = self.order.lock().await;
        let writer = Arc::clone(&self.writer);
        let data = data.to_vec();
        tokio::task::spawn_blocking(move || {
            let mut guard = lock(&writer);
            let w = guard.as_mut().ok_or_else(|| {
                EngineError::Network("terminal: the session is closed".to_owned())
            })?;
            w.write_all(&data)
                .and_then(|()| w.flush())
                .map_err(|e| EngineError::from_io(&e, "terminal"))
        })
        .await
        .map_err(|e| EngineError::Internal(format!("terminal: {e}")))?
    }

    pub(crate) async fn resize(&self, size: PtySize) -> Result<()> {
        let master = Arc::clone(&self.master);
        tokio::task::spawn_blocking(move || {
            let guard = lock(&master);
            let m = guard.as_ref().ok_or_else(|| {
                EngineError::Network("terminal: the session is closed".to_owned())
            })?;
            m.resize(portable_pty::PtySize {
                rows: size.rows,
                cols: size.cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|e| pty_error("cannot resize", &e))
        })
        .await
        .map_err(|e| EngineError::Internal(format!("terminal: {e}")))?
    }

    pub(crate) async fn close(&self) {
        // SIGHUP (TerminateProcess on Windows): the shell and its jobs end like when a
        // terminal window closes.
        let _ = lock(&self.killer).kill();
        lock(&self.writer).take();
        if cfg!(windows) {
            lock(&self.master).take();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_program_is_a_shell() {
        let cmd = command_for(&LocalPtyInfo::default());
        assert!(cmd.is_default_prog() || cfg!(windows));
        assert_eq!(cmd.get_env("TERM").and_then(|v| v.to_str()), Some(TERM));
        assert_eq!(
            cmd.get_env("COLORTERM").and_then(|v| v.to_str()),
            Some("truecolor")
        );
    }

    #[test]
    fn an_explicit_program_and_folder_are_kept() {
        let cmd = command_for(&LocalPtyInfo {
            program: Some(vec!["/bin/sh".into(), "-i".into()]),
            cwd: Some(PathBuf::from("/tmp")),
            size: None,
        });
        assert!(!cmd.is_default_prog());
        assert_eq!(
            cmd.get_argv(),
            &vec![std::ffi::OsString::from("/bin/sh"), "-i".into()]
        );
        assert_eq!(
            cmd.get_cwd().map(|p| p.to_string_lossy().into_owned()),
            Some("/tmp".to_owned())
        );
    }
}
