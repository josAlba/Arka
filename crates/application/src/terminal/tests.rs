#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arka_domain::inventory::{Access, AccessKind, FtpSecurity, Port, SecretRef, Username};
use arka_domain::tasks::RemotePath;
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use futures::executor::block_on;

use super::dto::{TerminalKindDto, TerminalUnavailableDto};
use super::ports::{
    TermSize, TerminalEnd, TerminalHost, TerminalHosts, TerminalSession, TerminalSink, UtcTime,
};
use super::{
    CloseTerminal, ListTerminalTargets, MAX_SESSIONS, OpenTerminal, TerminalContext,
    TerminalSessions, Unavailable, register_commands, register_queries, terminal_access,
};
use crate::bus::{CommandBus, NoTransaction, QueryBus};
use crate::dto::{ActivityCategory, ActivityLevel};
use crate::error::AppError;
use crate::ops::ports::ActivityRecorder;
use crate::ports::{ConnectorError, ConnectorErrorKind, RepoError, ResolvedAccess};
use crate::testing::{FINGERPRINT, TestEnv, mysql_access, sftp_access};

// --- Fakes -------------------------------------------------------------------------------------

#[derive(Default)]
struct Activity(Mutex<Vec<(ActivityCategory, ActivityLevel, &'static str, String)>>);

#[async_trait]
impl ActivityRecorder for Activity {
    async fn record(
        &self,
        _at: DateTime<Utc>,
        category: ActivityCategory,
        level: ActivityLevel,
        key: &'static str,
        message: String,
    ) -> Result<(), RepoError> {
        self.0.lock().unwrap().push((category, level, key, message));
        Ok(())
    }
}

/// What the UI received.
#[derive(Default)]
struct UiSink {
    output: Mutex<Vec<u8>>,
    ended: Mutex<Option<TerminalEnd>>,
}

#[async_trait]
impl TerminalSink for UiSink {
    fn output(&self, data: Vec<u8>) {
        self.output.lock().unwrap().extend(data);
    }

    async fn ended(&self, end: TerminalEnd) {
        *self.ended.lock().unwrap() = Some(end);
    }
}

/// An echo session: what is written comes back; `exit` ends it.
struct EchoSession {
    sink: Arc<dyn TerminalSink>,
    size: Mutex<TermSize>,
    closed: Mutex<bool>,
}

#[async_trait]
impl TerminalSession for EchoSession {
    async fn write(&self, data: &[u8]) -> Result<(), ConnectorError> {
        if *self.closed.lock().unwrap() {
            return Err(ConnectorError::new(ConnectorErrorKind::Network, "closed"));
        }
        self.sink.output(data.to_vec());
        if data == b"exit\n" {
            *self.closed.lock().unwrap() = true;
            self.sink.ended(TerminalEnd::Exited { code: Some(0) }).await;
        }
        Ok(())
    }

    async fn resize(&self, size: TermSize) -> Result<(), ConnectorError> {
        *self.size.lock().unwrap() = size;
        Ok(())
    }

    async fn close(&self) {
        let was = std::mem::replace(&mut *self.closed.lock().unwrap(), true);
        if !was {
            self.sink.ended(TerminalEnd::Exited { code: None }).await;
        }
    }
}

/// How a session was opened: the access, the folder, the size and the resolved secrets.
type Opened = (AccessKind, Option<String>, TermSize, Vec<String>);

/// Opens echo sessions and remembers how it was asked to.
#[derive(Default)]
struct EchoHost {
    opened: Mutex<Vec<Opened>>,
    sessions: Mutex<Vec<Arc<EchoSession>>>,
    /// The next session ends before `open` returns.
    end_at_once: Mutex<bool>,
}

struct Shared(Arc<EchoSession>);

#[async_trait]
impl TerminalSession for Shared {
    async fn write(&self, data: &[u8]) -> Result<(), ConnectorError> {
        self.0.write(data).await
    }
    async fn resize(&self, size: TermSize) -> Result<(), ConnectorError> {
        self.0.resize(size).await
    }
    async fn close(&self) {
        self.0.close().await;
    }
}

#[async_trait]
impl TerminalHost for EchoHost {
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
        let secrets = match &conn.access {
            Access::Sftp { auth, .. } => match auth {
                arka_domain::inventory::SshAuth::Password(r) => conn
                    .secret(r)
                    .map(|s| secrecy::ExposeSecret::expose_secret(s).to_owned())
                    .into_iter()
                    .collect(),
                arka_domain::inventory::SshAuth::PrivateKey { .. } => vec![],
            },
            _ => vec![],
        };
        self.opened.lock().unwrap().push((
            conn.kind(),
            cwd.map(|c| c.as_str().to_owned()),
            size,
            secrets,
        ));
        let session = Arc::new(EchoSession {
            sink: sink.clone(),
            size: Mutex::new(size),
            closed: Mutex::new(false),
        });
        if std::mem::take(&mut *self.end_at_once.lock().unwrap()) {
            *session.closed.lock().unwrap() = true;
            sink.ended(TerminalEnd::Exited { code: Some(1) }).await;
        }
        self.sessions.lock().unwrap().push(session.clone());
        Ok(Box::new(Shared(session)))
    }
}

struct Fixture {
    env: TestEnv,
    host: Arc<EchoHost>,
    activity: Arc<Activity>,
    sessions: Arc<TerminalSessions>,
    commands: CommandBus,
    queries: QueryBus,
}

fn fixture() -> Fixture {
    let env = TestEnv::new();
    env.secrets.insert("arka/web-01/sftp", "s3cret");
    let host = Arc::new(EchoHost::default());
    let activity = Arc::new(Activity::default());
    let sessions = Arc::new(TerminalSessions::new());
    let ctx = TerminalContext {
        sessions: sessions.clone(),
        hosts: Arc::new(
            TerminalHosts::new().with(&[AccessKind::Sftp, AccessKind::Local], host.clone()),
        ),
        servers: env.servers.clone(),
        secrets: env.secrets.clone(),
        activity: activity.clone(),
        clock: env.clock.clone(),
        time: Arc::new(UtcTime),
        connect_timeout: Duration::from_secs(10),
    };
    let commands = register_commands(CommandBus::builder(Arc::new(NoTransaction)), &ctx).build();
    let queries = register_queries(QueryBus::builder(), &ctx).build();
    Fixture {
        env,
        host,
        activity,
        sessions,
        commands,
        queries,
    }
}

fn open(server_id: String, cwd: Option<&str>, sink: Arc<UiSink>) -> OpenTerminal {
    OpenTerminal {
        server_id,
        cwd: cwd.map(str::to_owned),
        size: TermSize {
            cols: 120,
            rows: 40,
        },
        sink,
    }
}

fn ftp_access() -> Access {
    Access::Ftp {
        port: Port::new(21).unwrap(),
        user: Username::new("ftp").unwrap(),
        secret: SecretRef::new("arka/web-01/ftp").unwrap(),
        security: FtpSecurity::Plain,
        certificate: None,
    }
}

// --- Availability ------------------------------------------------------------------------------

#[test]
fn availability_follows_the_accesses() {
    let f = fixture();
    let check =
        |name: &str, accesses: Vec<Access>| terminal_access(&f.env.seed_server(name, accesses));
    assert_eq!(check("mac", vec![Access::local()]), Ok(AccessKind::Local));
    assert_eq!(
        check("web", vec![mysql_access(), sftp_access(Some(FINGERPRINT))]),
        Ok(AccessKind::Sftp)
    );
    assert_eq!(
        check("new", vec![sftp_access(None)]),
        Err(Unavailable::HostKeyUnknown)
    );
    assert_eq!(check("ftp", vec![ftp_access()]), Err(Unavailable::FtpOnly));
    assert_eq!(
        check("db", vec![mysql_access()]),
        Err(Unavailable::DatabaseOnly)
    );
}

#[test]
fn targets_list_every_server_with_its_reason() {
    let f = fixture();
    let mac = f.env.seed_server("mac", vec![Access::local()]);
    let ftp = f.env.seed_server("ftp", vec![ftp_access()]);
    let targets = block_on(f.queries.ask(ListTerminalTargets)).unwrap();
    let of = |id: String| targets.iter().find(|t| t.server_id == id).unwrap().clone();
    assert_eq!(of(mac.id().to_string()).kind, Some(TerminalKindDto::Local));
    assert_eq!(of(mac.id().to_string()).unavailable, None);
    assert_eq!(of(ftp.id().to_string()).kind, None);
    assert_eq!(
        of(ftp.id().to_string()).unavailable,
        Some(TerminalUnavailableDto::FtpOnly)
    );
}

// --- Sessions ----------------------------------------------------------------------------------

#[test]
fn a_session_echoes_resizes_and_closes_with_one_activity_entry() {
    let f = fixture();
    let server = f
        .env
        .seed_server("web-01", vec![sftp_access(Some(FINGERPRINT))]);
    let ui = Arc::new(UiSink::default());
    let opened = block_on(f.commands.dispatch(open(
        server.id().to_string(),
        Some("/var/www/shop/"),
        ui.clone(),
    )))
    .unwrap();
    assert_eq!(opened.kind, TerminalKindDto::Ssh);
    assert_eq!(opened.server_name, "web-01");
    assert_eq!(opened.cwd.as_deref(), Some("/var/www/shop"));
    assert!(f.sessions.contains(&opened.terminal_id));
    {
        let calls = f.host.opened.lock().unwrap();
        let (kind, cwd, size, secrets) = &calls[0];
        assert_eq!(*kind, AccessKind::Sftp);
        assert_eq!(cwd.as_deref(), Some("/var/www/shop"));
        assert_eq!(
            *size,
            TermSize {
                cols: 120,
                rows: 40
            }
        );
        // The secrets of the access were resolved from the keychain.
        assert_eq!(secrets, &vec!["s3cret".to_owned()]);
    }

    block_on(f.sessions.write(&opened.terminal_id, b"ls -la\n")).unwrap();
    assert_eq!(&*ui.output.lock().unwrap(), b"ls -la\n");
    block_on(
        f.sessions
            .resize(&opened.terminal_id, TermSize { cols: 80, rows: 20 }),
    )
    .unwrap();
    assert_eq!(
        *f.host.sessions.lock().unwrap()[0].size.lock().unwrap(),
        TermSize { cols: 80, rows: 20 }
    );

    block_on(f.commands.dispatch(CloseTerminal {
        terminal_id: opened.terminal_id.clone(),
    }))
    .unwrap();
    assert!(!f.sessions.contains(&opened.terminal_id));
    assert_eq!(
        *ui.ended.lock().unwrap(),
        Some(TerminalEnd::Exited { code: None })
    );
    // Closing twice is fine; writing to a closed session is not found.
    block_on(f.commands.dispatch(CloseTerminal {
        terminal_id: opened.terminal_id.clone(),
    }))
    .unwrap();
    assert!(matches!(
        block_on(f.sessions.write(&opened.terminal_id, b"x")),
        Err(AppError::NotFound { .. })
    ));

    let entries = f.activity.0.lock().unwrap();
    assert_eq!(entries.len(), 1);
    let (category, level, key, message) = &entries[0];
    assert_eq!(*category, ActivityCategory::Terminal);
    assert_eq!(*level, ActivityLevel::Info);
    assert_eq!(*key, "terminal.session");
    assert!(
        message.starts_with("Terminal abierta en web-01 ("),
        "{message}"
    );
    // Only when and where: nothing typed or shown.
    assert!(!message.contains("ls -la"));
}

#[test]
fn a_shell_that_exits_leaves_the_registry() {
    let f = fixture();
    let server = f.env.seed_server("mac", vec![Access::local()]);
    let ui = Arc::new(UiSink::default());
    let opened = block_on(
        f.commands
            .dispatch(open(server.id().to_string(), None, ui.clone())),
    )
    .unwrap();
    assert_eq!(opened.kind, TerminalKindDto::Local);
    block_on(f.sessions.write(&opened.terminal_id, b"exit\n")).unwrap();
    assert!(!f.sessions.contains(&opened.terminal_id));
    assert_eq!(
        *ui.ended.lock().unwrap(),
        Some(TerminalEnd::Exited { code: Some(0) })
    );
    assert_eq!(f.activity.0.lock().unwrap().len(), 1);
}

#[test]
fn a_session_that_ends_while_opening_is_not_registered() {
    let f = fixture();
    let server = f.env.seed_server("mac", vec![Access::local()]);
    *f.host.end_at_once.lock().unwrap() = true;
    let ui = Arc::new(UiSink::default());
    let opened = block_on(
        f.commands
            .dispatch(open(server.id().to_string(), None, ui.clone())),
    )
    .unwrap();
    assert!(!f.sessions.contains(&opened.terminal_id));
    assert!(f.sessions.is_empty());
    assert!(ui.ended.lock().unwrap().is_some());
}

#[test]
fn a_lost_connection_is_a_warning() {
    let f = fixture();
    let server = f
        .env
        .seed_server("web-01", vec![sftp_access(Some(FINGERPRINT))]);
    let ui = Arc::new(UiSink::default());
    block_on(
        f.commands
            .dispatch(open(server.id().to_string(), None, ui.clone())),
    )
    .unwrap();
    let session = f.host.sessions.lock().unwrap()[0].clone();
    block_on(session.sink.ended(TerminalEnd::Lost {
        reason: "the connection to web-01 was lost".into(),
    }));
    assert!(f.sessions.is_empty());
    let entries = f.activity.0.lock().unwrap();
    assert_eq!(entries[0].1, ActivityLevel::Warn);
    assert!(entries[0].3.ends_with("se perdió la conexión"));
    assert!(matches!(
        *ui.ended.lock().unwrap(),
        Some(TerminalEnd::Lost { .. })
    ));
}

#[test]
fn servers_without_a_shell_are_refused_with_their_reason() {
    let f = fixture();
    let ui = || Arc::new(UiSink::default());
    let ftp = f.env.seed_server("ftp", vec![ftp_access()]);
    let err = block_on(f.commands.dispatch(open(ftp.id().to_string(), None, ui()))).unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Connector {
                code: "TerminalFtpOnly",
                ..
            }
        ),
        "{err:?}"
    );
    let new = f.env.seed_server("new", vec![sftp_access(None)]);
    let err = block_on(f.commands.dispatch(open(new.id().to_string(), None, ui()))).unwrap_err();
    assert!(
        matches!(
            err,
            AppError::Connector {
                code: "HostKeyUnknown",
                ..
            }
        ),
        "{err:?}"
    );
    assert!(f.host.opened.lock().unwrap().is_empty());
}

#[test]
fn invalid_input_is_refused_before_connecting() {
    let f = fixture();
    let server = f.env.seed_server("mac", vec![Access::local()]);
    let ui = Arc::new(UiSink::default());
    for cwd in ["relative/path", "/tmp/../etc", "/tmp\nreboot"] {
        let err = block_on(f.commands.dispatch(open(
            server.id().to_string(),
            Some(cwd),
            ui.clone(),
        )))
        .unwrap_err();
        assert!(matches!(err, AppError::Validation(_)), "{cwd}: {err:?}");
    }
    let err = block_on(f.commands.dispatch(open("nope".into(), None, ui))).unwrap_err();
    assert!(matches!(err, AppError::Validation(_)), "{err:?}");
    assert!(f.host.opened.lock().unwrap().is_empty());
}

#[test]
fn the_number_of_sessions_is_bounded() {
    let f = fixture();
    let server = f.env.seed_server("mac", vec![Access::local()]);
    for _ in 0..MAX_SESSIONS {
        block_on(f.commands.dispatch(open(
            server.id().to_string(),
            None,
            Arc::new(UiSink::default()),
        )))
        .unwrap();
    }
    let err = block_on(f.commands.dispatch(open(
        server.id().to_string(),
        None,
        Arc::new(UiSink::default()),
    )))
    .unwrap_err();
    assert!(matches!(err, AppError::Unavailable(_)), "{err:?}");
    assert_eq!(f.sessions.servers().len(), MAX_SESSIONS);
    block_on(f.sessions.close_all());
    assert!(f.sessions.is_empty());
    assert_eq!(f.activity.0.lock().unwrap().len(), MAX_SESSIONS);
}
