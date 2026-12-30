//! Terminals (SDD §14.11): a local PTY (always) and a shell over SSH against
//! `linuxserver/openssh-server` in Docker (`--ignored`): echo, resize, close, exit code,
//! working directory, disconnection, host keys and several sessions at once.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::time::Duration;

use arka_engines::EngineError;
use arka_engines::sftp::{self, SftpAuth, SftpConnInfo};
#[cfg(unix)]
use arka_engines::ssh_pty::local::{self, LocalPtyInfo};
use arka_engines::ssh_pty::ssh::{self, SshPtyInfo};
use arka_engines::ssh_pty::{PtyEvent, PtySession, PtySize};
use arka_engines::ssh_tunnel::SshTunnelInfo;
use secrecy::SecretString;
use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::runners::AsyncRunner;
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio::sync::mpsc::Receiver;

const WAIT: Duration = Duration::from_secs(20);

/// Output until `marker` appears (or panics after `WAIT`). Returns everything read.
async fn read_until(rx: &mut Receiver<PtyEvent>, marker: &str) -> String {
    let mut seen = String::new();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let event = tokio::time::timeout_at(deadline, rx.recv())
            .await
            .unwrap_or_else(|_| panic!("`{marker}` not seen; output so far:\n{seen}"));
        match event {
            Some(PtyEvent::Output(bytes)) => {
                seen.push_str(&String::from_utf8_lossy(&bytes));
                if seen.contains(marker) {
                    return seen;
                }
            }
            Some(other) => panic!("`{marker}` not seen, the session ended: {other:?}\n{seen}"),
            None => panic!("`{marker}` not seen, the channel closed\n{seen}"),
        }
    }
}

/// The last event (output is skipped).
async fn end_of(rx: &mut Receiver<PtyEvent>) -> PtyEvent {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(40);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Some(PtyEvent::Output(_))) => {}
            Ok(Some(end)) => {
                // Nothing after the end.
                assert!(rx.recv().await.is_none());
                return end;
            }
            Ok(None) => panic!("the channel closed without an end event"),
            Err(_) => panic!("the session did not end"),
        }
    }
}

async fn type_line(session: &PtySession, line: &str) {
    session.write(format!("{line}\n").as_bytes()).await.unwrap();
}

// --- Local (Unix shells: `/bin/sh`, `stty`, `$((…))`) ------------------------------------------

#[cfg(unix)]
fn sh() -> LocalPtyInfo {
    LocalPtyInfo {
        program: Some(vec!["/bin/sh".into()]),
        cwd: None,
        size: Some(PtySize { cols: 80, rows: 24 }),
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn local_echo_resize_and_exit_code() {
    let (session, mut rx) = local::open(&sh()).await.unwrap();
    // The marker is computed by the shell: the echo of the typed line does not contain it.
    type_line(&session, "echo arka-$((40 + 2))").await;
    read_until(&mut rx, "arka-42").await;
    // Wait for the prompt before resizing: the readline of bash (`/bin/sh` on macOS) reads the
    // window size and writes it back just before showing it, undoing a resize in between. The
    // quotes keep the echo of the typed line from matching.
    type_line(&session, r#"PS1='rea''dy> '"#).await;
    read_until(&mut rx, "ready> ").await;

    session
        .resize(PtySize {
            cols: 101,
            rows: 33,
        })
        .await
        .unwrap();
    type_line(&session, "stty size").await;
    read_until(&mut rx, "33 101").await;

    type_line(&session, "exit 3").await;
    assert_eq!(end_of(&mut rx).await, PtyEvent::Exited { code: Some(3) });
    // Writing to a closed session fails, it does not hang.
    session.close().await;
    assert!(session.write(b"x").await.is_err());
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn local_shell_opens_in_the_folder() {
    let dir = tempfile::tempdir().unwrap();
    let canonical = dir.path().canonicalize().unwrap();
    let (session, mut rx) = local::open(&LocalPtyInfo {
        cwd: Some(canonical.clone()),
        ..sh()
    })
    .await
    .unwrap();
    type_line(&session, "pwd -P; echo end-$((1 + 1))").await;
    let out = read_until(&mut rx, "end-2").await;
    assert!(
        out.contains(&*canonical.to_string_lossy()),
        "{out} does not show {}",
        canonical.display()
    );
    session.close().await;
    assert!(matches!(end_of(&mut rx).await, PtyEvent::Exited { .. }));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn closing_a_local_session_ends_it() {
    let (session, mut rx) = local::open(&sh()).await.unwrap();
    type_line(&session, "echo ready-$((2 * 3))").await;
    read_until(&mut rx, "ready-6").await;
    session.close().await;
    session.close().await; // idempotent
    assert!(matches!(end_of(&mut rx).await, PtyEvent::Exited { .. }));
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn several_local_sessions_at_once_do_not_mix() {
    let mut tasks = Vec::new();
    for i in 0..6_u32 {
        tasks.push(tokio::spawn(async move {
            let (session, mut rx) = local::open(&sh()).await.unwrap();
            type_line(&session, &format!("echo s{i}-$(( {i} * 100 + 7 ))")).await;
            let out = read_until(&mut rx, &format!("s{i}-{}", i * 100 + 7)).await;
            for other in (0..6).filter(|o| *o != i) {
                assert!(!out.contains(&format!("s{other}-{}", other * 100 + 7)));
            }
            type_line(&session, "exit").await;
            assert!(matches!(end_of(&mut rx).await, PtyEvent::Exited { .. }));
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn the_login_shell_of_the_user_starts() {
    let (session, mut rx) = local::open(&LocalPtyInfo::default()).await.unwrap();
    // zsh, bash or fish join the quoted halves: the echo of the typed line does not match.
    type_line(&session, "echo arka-login-o''k").await;
    read_until(&mut rx, "arka-login-ok").await;
    session.close().await;
    assert!(matches!(end_of(&mut rx).await, PtyEvent::Exited { .. }));
}

// --- SSH (Docker) ------------------------------------------------------------------------------

const SSH_USER: &str = "deploy";
const SSH_PASSWORD: &str = "terminal-Arka1";

struct Lab {
    container: ContainerAsync<GenericImage>,
    port: u16,
    fingerprint: String,
}

async fn exec(container: &ContainerAsync<GenericImage>, script: &str) -> i64 {
    let res = container
        .exec(ExecCommand::new(["sh", "-c", script]).with_cmd_ready_condition(CmdWaitFor::exit()))
        .await
        .unwrap();
    res.exit_code().await.unwrap().unwrap_or(-1)
}

impl Lab {
    async fn start() -> Self {
        let container = GenericImage::new("linuxserver/openssh-server", "latest")
            .with_exposed_port(2222.tcp())
            .with_wait_for(WaitFor::message_on_stdout("[ls.io-init] done."))
            .with_env_var("PUID", "1000")
            .with_env_var("PGID", "1000")
            .with_env_var("USER_NAME", SSH_USER)
            .with_env_var("USER_PASSWORD", SSH_PASSWORD)
            .with_env_var("PASSWORD_ACCESS", "true")
            .with_startup_timeout(Duration::from_secs(120))
            .start()
            .await
            .expect("start linuxserver/openssh-server");
        let port = container.get_host_port_ipv4(2222).await.unwrap();
        assert_eq!(
            exec(&container, "mkdir -p /tmp/it\\'s && chmod 777 /tmp/it\\'s").await,
            0
        );
        // The fingerprint the user confirmed when testing the access (TOFU).
        let mut fingerprint = None;
        for _ in 0..30 {
            let Ok(key) = arka_engines::ssh_tunnel::scan_host_key("127.0.0.1", port).await else {
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            };
            match sftp::probe(&SftpConnInfo {
                host: "127.0.0.1".into(),
                port,
                user: SSH_USER.into(),
                auth: SftpAuth::Password(SecretString::from(SSH_PASSWORD)),
                expected_host_key: Some(key),
                jump: None,
            })
            .await
            {
                Ok(p) => {
                    fingerprint = Some(p.host_key_fingerprint);
                    break;
                }
                Err(_) => tokio::time::sleep(Duration::from_millis(500)).await,
            }
        }
        Self {
            container,
            port,
            fingerprint: fingerprint.expect("sshd accepts logins"),
        }
    }

    fn info(&self, cwd: Option<&str>) -> SshPtyInfo {
        SshPtyInfo {
            login: SshTunnelInfo {
                host: "127.0.0.1".into(),
                port: self.port,
                user: SSH_USER.into(),
                auth: SftpAuth::Password(SecretString::from(SSH_PASSWORD)),
                expected_host_key: Some(self.fingerprint.clone()),
                jump: None,
            },
            cwd: cwd.map(str::to_owned),
            size: PtySize { cols: 80, rows: 24 },
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires Docker (linuxserver/openssh-server)"]
async fn ssh_terminal_end_to_end() {
    let lab = Lab::start().await;

    // Echo, resize and exit code.
    let (session, mut rx) = ssh::open(&lab.info(None)).await.unwrap();
    type_line(&session, "echo arka-$((40 + 2))").await;
    read_until(&mut rx, "arka-42").await;
    session
        .resize(PtySize {
            cols: 101,
            rows: 33,
        })
        .await
        .unwrap();
    type_line(&session, "stty size").await;
    read_until(&mut rx, "33 101").await;
    type_line(&session, "echo $TERM-$((1 + 1))").await;
    read_until(&mut rx, "xterm-256color-2").await;
    type_line(&session, "exit 4").await;
    assert_eq!(end_of(&mut rx).await, PtyEvent::Exited { code: Some(4) });
    assert!(session.write(b"x").await.is_err());

    // A working directory (with a quote in its name).
    let (session, mut rx) = ssh::open(&lab.info(Some("/tmp/it's"))).await.unwrap();
    type_line(&session, "pwd; echo end-$((1 + 1))").await;
    let out = read_until(&mut rx, "end-2").await;
    assert!(out.contains("/tmp/it's"), "{out}");
    // Closing from Arka.
    session.close().await;
    session.close().await;
    assert!(matches!(end_of(&mut rx).await, PtyEvent::Exited { .. }));

    // Several sessions at once on the multi-threaded runtime.
    let mut tasks = Vec::new();
    for i in 0..4_u32 {
        let info = lab.info(None);
        tasks.push(tokio::spawn(async move {
            let (session, mut rx) = ssh::open(&info).await.unwrap();
            type_line(&session, &format!("echo s{i}-$(( {i} * 100 + 7 ))")).await;
            read_until(&mut rx, &format!("s{i}-{}", i * 100 + 7)).await;
            type_line(&session, "exit").await;
            assert!(matches!(end_of(&mut rx).await, PtyEvent::Exited { .. }));
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }

    // A changed host key is refused before logging in.
    let mut wrong = lab.info(None);
    wrong.login.expected_host_key =
        Some("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
    assert!(matches!(
        ssh::open(&wrong).await.err(),
        Some(EngineError::HostKeyMismatch { .. })
    ));
    // And an unconfirmed one never connects.
    let mut unknown = lab.info(None);
    unknown.login.expected_host_key = None;
    assert!(matches!(
        ssh::open(&unknown).await.err(),
        Some(EngineError::PermissionDenied(_))
    ));

    // The connection drops: the session reports it as lost (not as an exit).
    let (session, mut rx) = ssh::open(&lab.info(None)).await.unwrap();
    type_line(&session, "echo before-$((5 + 5))").await;
    read_until(&mut rx, "before-10").await;
    exec(&lab.container, "pkill -9 sshd || killall -9 sshd").await;
    assert!(
        matches!(end_of(&mut rx).await, PtyEvent::Lost { .. }),
        "a dropped connection is reported as lost"
    );
    drop(lab);
}
