//! [`TerminalHost`] over `arka_engines::ssh_pty` (SDD §11.6, §14.11): a shell over SSH with
//! the login of the SFTP access (only to a confirmed host key) and a local shell for
//! "Este Mac" (the login shell; PowerShell on Windows).
//!
//! Every session has one task that moves the events of the PTY to the sink of the
//! application, and ends it with exactly one `ended`.

use std::sync::Arc;

use arka_application::ports::{ConnectorError, ConnectorErrorKind, ResolvedAccess};
use arka_application::terminal::ports::{
    TermSize, TerminalEnd, TerminalHost, TerminalSession, TerminalSink,
};
use arka_domain::inventory::AccessKind;
use arka_domain::tasks::RemotePath;
use arka_engines::ssh_pty::local::{self, LocalPtyInfo};
use arka_engines::ssh_pty::ssh::{self, SshPtyInfo};
use arka_engines::ssh_pty::{PtyEvent, PtySession, PtySize};
use arka_engines::ssh_tunnel::SshTunnelInfo;
use async_trait::async_trait;
use tokio::sync::mpsc;

use crate::connectors::{HostKeyPolicy, conn_info, map_engine_error, native_path};

/// Opens terminals over SSH (SFTP accesses) and on this computer (`Local`).
#[derive(Debug, Clone, Copy, Default)]
pub struct PtyTerminalHost;

impl PtyTerminalHost {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

const fn pty_size(size: TermSize) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
    }
}

#[async_trait]
impl TerminalHost for PtyTerminalHost {
    fn supports(&self, access: AccessKind) -> bool {
        matches!(access, AccessKind::Sftp | AccessKind::Local)
    }

    async fn open(
        &self,
        conn: &ResolvedAccess,
        cwd: Option<&RemotePath>,
        size: TermSize,
        sink: Arc<dyn TerminalSink>,
    ) -> Result<Box<dyn TerminalSession>, ConnectorError> {
        let size = pty_size(size);
        let (session, events) = match conn.kind() {
            AccessKind::Sftp => {
                // A terminal never trusts a key on first use.
                let info = conn_info(conn, HostKeyPolicy::RequireTrusted)?;
                ssh::open(&SshPtyInfo {
                    login: SshTunnelInfo {
                        host: info.host,
                        port: info.port,
                        user: info.user,
                        auth: info.auth,
                        expected_host_key: info.expected_host_key,
                        jump: info.jump.map(Box::new),
                    },
                    cwd: cwd.map(|c| c.as_str().to_owned()),
                    size,
                })
                .await
            }
            AccessKind::Local => {
                local::open(&LocalPtyInfo {
                    program: None,
                    cwd: cwd.map(|c| native_path(c.as_str())),
                    size: Some(size),
                })
                .await
            }
            other => {
                return Err(ConnectorError::new(
                    ConnectorErrorKind::Unsupported,
                    format!("no terminal for {other} accesses"),
                ));
            }
        }
        .map_err(map_engine_error)?;
        tokio::spawn(forward(events, sink));
        Ok(Box::new(PtyTerminal(session)))
    }
}

/// PTY events → the sink, then exactly one `ended`.
async fn forward(mut events: mpsc::Receiver<PtyEvent>, sink: Arc<dyn TerminalSink>) {
    let end = loop {
        match events.recv().await {
            Some(PtyEvent::Output(bytes)) => sink.output(bytes),
            Some(PtyEvent::Exited { code }) => break TerminalEnd::Exited { code },
            Some(PtyEvent::Lost { reason }) => break TerminalEnd::Lost { reason },
            None => break TerminalEnd::Exited { code: None },
        }
    };
    sink.ended(end).await;
}

struct PtyTerminal(PtySession);

#[async_trait]
impl TerminalSession for PtyTerminal {
    async fn write(&self, data: &[u8]) -> Result<(), ConnectorError> {
        self.0.write(data).await.map_err(map_engine_error)
    }

    async fn resize(&self, size: TermSize) -> Result<(), ConnectorError> {
        self.0
            .resize(pty_size(size))
            .await
            .map_err(map_engine_error)
    }

    async fn close(&self) {
        self.0.close().await;
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use std::sync::Mutex;
    use std::time::Duration;

    use arka_domain::inventory::Host;
    use arka_domain::shared::ServerId;

    use super::*;

    #[derive(Default)]
    struct Collect {
        out: Mutex<Vec<u8>>,
        end: Mutex<Option<TerminalEnd>>,
        notify: tokio::sync::Notify,
    }

    #[async_trait]
    impl TerminalSink for Collect {
        fn output(&self, data: Vec<u8>) {
            self.out.lock().unwrap().extend(data);
            self.notify.notify_waiters();
        }
        async fn ended(&self, end: TerminalEnd) {
            *self.end.lock().unwrap() = Some(end);
            self.notify.notify_waiters();
        }
    }

    // The local shells of the tests below are Unix ones.
    #[cfg(unix)]
    impl Collect {
        async fn wait_for(&self, pred: impl Fn(&Self) -> bool) {
            tokio::time::timeout(Duration::from_secs(20), async {
                while !pred(self) {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "not seen; output: {}",
                    String::from_utf8_lossy(&self.out.lock().unwrap())
                )
            });
        }
    }

    #[cfg(unix)]
    fn local() -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("localhost").unwrap(),
            arka_domain::inventory::Access::local(),
            Duration::from_secs(10),
            vec![],
        )
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_local_terminal_echoes_and_ends_once() {
        let sink = Arc::new(Collect::default());
        let dir = tempfile::tempdir().unwrap();
        let cwd = RemotePath::new(dir.path().canonicalize().unwrap().to_string_lossy()).unwrap();
        let session = PtyTerminalHost
            .open(
                &local(),
                Some(&cwd),
                TermSize { cols: 90, rows: 30 },
                sink.clone(),
            )
            .await
            .unwrap();
        session.write(b"echo arka-o''k; pwd -P\n").await.unwrap();
        let shown = |s: &Collect| String::from_utf8_lossy(&s.out.lock().unwrap()).into_owned();
        sink.wait_for(|s| shown(s).contains("arka-ok") && shown(s).contains(cwd.as_str()))
            .await;
        session
            .resize(TermSize {
                cols: 100,
                rows: 31,
            })
            .await
            .unwrap();
        session.close().await;
        sink.wait_for(|s| s.end.lock().unwrap().is_some()).await;
        assert!(matches!(
            *sink.end.lock().unwrap(),
            Some(TerminalEnd::Exited { .. })
        ));
    }

    /// Several sessions at once through the application registry, on the multi-threaded
    /// runtime: each one gets only its own output and ends on its own.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn several_local_terminals_in_parallel() {
        use arka_application::terminal::TerminalSessions;
        let mut tasks = Vec::new();
        for i in 0..5_u32 {
            tasks.push(tokio::spawn(async move {
                let sink = Arc::new(Collect::default());
                let session = PtyTerminalHost
                    .open(
                        &local(),
                        None,
                        TermSize { cols: 80, rows: 24 },
                        sink.clone(),
                    )
                    .await
                    .unwrap();
                let marker = format!("par-{}-x", i * 11 + 3);
                session
                    .write(format!("echo par-$(( {i} * 11 + 3 ))-x\n").as_bytes())
                    .await
                    .unwrap();
                let shown =
                    |s: &Collect| String::from_utf8_lossy(&s.out.lock().unwrap()).into_owned();
                sink.wait_for(|s| shown(s).contains(&marker)).await;
                for other in (0..5).filter(|o| *o != i) {
                    assert!(!shown(&sink).contains(&format!("par-{}-x", other * 11 + 3)));
                }
                session.write(b"exit\n").await.unwrap();
                sink.wait_for(|s| s.end.lock().unwrap().is_some()).await;
            }));
        }
        for t in tasks {
            t.await.unwrap();
        }
        assert!(TerminalSessions::new().is_empty());
    }

    #[tokio::test]
    async fn an_sftp_access_without_a_confirmed_key_is_refused() {
        let conn = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("192.0.2.1").unwrap(),
            arka_application::testing::sftp_access(None),
            Duration::from_secs(1),
            vec![],
        );
        let err = PtyTerminalHost
            .open(
                &conn,
                None,
                TermSize { cols: 80, rows: 24 },
                Arc::new(Collect::default()),
            )
            .await
            .err()
            .unwrap();
        assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
    }

    #[test]
    fn it_supports_ssh_and_this_computer() {
        assert!(PtyTerminalHost.supports(AccessKind::Sftp));
        assert!(PtyTerminalHost.supports(AccessKind::Local));
        assert!(!PtyTerminalHost.supports(AccessKind::Ftp));
        assert!(!PtyTerminalHost.supports(AccessKind::MySql));
    }
}
