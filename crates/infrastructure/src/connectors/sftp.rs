//! SFTP connector over `arka_engines::sftp` (`russh` + `russh-sftp`).
//!
//! - Backups refuse a server whose host key was never confirmed (`HostKeyUnknown`) and a
//!   changed key (`HostKeyMismatch`). Only [`AccessTester`] connects to an unknown key, to
//!   report it for the user to trust (TOFU, SDD §16).
//! - A backup opens every file of the listing: the authenticated session is cached per
//!   server/access and reused while it is in use (idle sessions are dropped after
//!   [`SftpConnector::IDLE_TIMEOUT`]).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use arka_application::ports::{
    AccessTestReport, AccessTester, ConnectorError, ConnectorErrorKind, FileFilter, FileListing,
    FileSource, ListingObserver, RemoteEntry, ResolvedAccess,
};
use arka_domain::inventory::{Access, AccessKind, HostKeyFingerprint, SshAuth};
use arka_domain::shared::ServerId;
use arka_domain::tasks::RemotePath;
use arka_engines::sftp::{self, SftpAuth, SftpClient, SftpConnInfo};
use async_trait::async_trait;
use futures::io::AsyncRead;
use tokio_util::sync::CancellationToken;

use super::compat::TokioRead;
use super::errors::map_engine_error;
use super::files::{
    IgnoreCollector, ScanBridge, cancellable, engine_filter, hooks, into_listing, one_level,
    to_port_entry,
};
use super::mysql::with_timeout;
use super::tunnel::tunnel_info;

/// Whether an unknown host key is acceptable (only to test an access).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HostKeyPolicy {
    RequireTrusted,
    TrustOnFirstUse,
}

/// Connection data of a resolved SFTP access.
pub(crate) fn conn_info(
    conn: &ResolvedAccess,
    policy: HostKeyPolicy,
) -> Result<SftpConnInfo, ConnectorError> {
    let Access::Sftp {
        port,
        user,
        auth,
        host_key,
        jump,
    } = &conn.access
    else {
        return Err(ConnectorError::new(
            ConnectorErrorKind::InvalidInput,
            format!("not an SFTP access: {}", conn.kind()),
        ));
    };
    if host_key.is_none() && policy == HostKeyPolicy::RequireTrusted {
        return Err(ConnectorError::new(
            ConnectorErrorKind::HostKeyUnknown,
            format!("the SSH host key of {} was never confirmed", conn.host),
        ));
    }
    let secret = |reference| {
        conn.secret(reference).cloned().ok_or_else(|| {
            ConnectorError::new(
                ConnectorErrorKind::InvalidInput,
                format!("secret {reference} was not resolved"),
            )
        })
    };
    let auth = match auth {
        SshAuth::Password(reference) => SftpAuth::Password(secret(reference)?),
        SshAuth::PrivateKey { path, passphrase } => SftpAuth::PrivateKey {
            path: expand_home(path.as_str()),
            passphrase: passphrase.as_ref().map(secret).transpose()?,
        },
    };
    // The jump reuses the database tunnel: a bastion with its own login and its own TOFU key.
    let jump = jump
        .as_ref()
        .map(|j| tunnel_info(conn, j.tunnel(), policy))
        .transpose()?;
    Ok(SftpConnInfo {
        host: conn.host.to_string(),
        port: port.get(),
        user: user.as_str().to_owned(),
        auth,
        expected_host_key: host_key.as_ref().map(|k| k.as_str().to_owned()),
        jump,
    })
}

/// `~/x` (or `~\x`) → `<home>/x`: `$HOME` on macOS, `%USERPROFILE%` on Windows.
pub(crate) fn expand_home(path: &str) -> PathBuf {
    let rest = path.strip_prefix("~/").or_else(|| path.strip_prefix("~\\"));
    match (rest, dirs::home_dir()) {
        (Some(rest), Some(home)) => rest
            .split(['/', '\\'])
            .filter(|s| !s.is_empty())
            .fold(home, |p, s| p.join(s)),
        _ => PathBuf::from(path),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SessionKey {
    server: ServerId,
    host: String,
    port: u16,
    user: String,
    host_key: Option<String>,
    jump: Option<String>,
}

impl SessionKey {
    fn of(conn: &ResolvedAccess, info: &SftpConnInfo) -> Self {
        Self {
            server: conn.server_id,
            host: info.host.clone(),
            port: info.port,
            user: info.user.clone(),
            host_key: info.expected_host_key.clone(),
            jump: info.jump.as_ref().map(|j| {
                format!(
                    "{}:{}:{}:{}",
                    j.host,
                    j.port,
                    j.user,
                    j.expected_host_key.as_deref().unwrap_or("")
                )
            }),
        }
    }
}

struct Session {
    client: Arc<tokio::sync::OnceCell<SftpClient>>,
    last_used: Instant,
}

/// `FileSource` + `AccessTester` for [`AccessKind::Sftp`].
pub struct SftpConnector {
    sessions: Mutex<HashMap<SessionKey, Session>>,
    idle_timeout: Duration,
}

impl Default for SftpConnector {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for SftpConnector {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SftpConnector")
            .field("sessions", &self.lock().len())
            .finish_non_exhaustive()
    }
}

impl SftpConnector {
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

    /// A cached session or a new one (with the access' connect timeout).
    pub(crate) async fn client(&self, conn: &ResolvedAccess) -> Result<SftpClient, ConnectorError> {
        let info = conn_info(conn, HostKeyPolicy::RequireTrusted)?;
        let key = SessionKey::of(conn, &info);
        let client = {
            let mut sessions = self.lock();
            let now = Instant::now();
            sessions.retain(|_, s| {
                !s.client.get().is_some_and(SftpClient::is_broken)
                    && (now.duration_since(s.last_used) < self.idle_timeout
                        || Arc::strong_count(&s.client) > 1
                        || s.client.get().is_some_and(SftpClient::in_use))
            });
            let session = sessions.entry(key).or_insert_with(|| Session {
                client: Arc::default(),
                last_used: now,
            });
            session.last_used = now;
            session.client.clone()
        };
        client
            .get_or_try_init(|| {
                with_timeout(conn.connect_timeout, "sftp", async {
                    sftp::connect(&info).await.map_err(map_engine_error)
                })
            })
            .await
            .cloned()
    }

    /// Forgets the cached session of an access (after a connection error).
    fn evict(&self, conn: &ResolvedAccess, failed: &SftpClient) {
        if let Ok(info) = conn_info(conn, HostKeyPolicy::RequireTrusted) {
            let key = SessionKey::of(conn, &info);
            let mut sessions = self.lock();
            if sessions
                .get(&key)
                .and_then(|s| s.client.get())
                .is_some_and(|client| client.same_session(failed))
            {
                sessions.remove(&key);
            }
        }
    }

    /// Closes every cached session (application shutdown).
    pub async fn close_all(&self) {
        let sessions: Vec<Session> = self.lock().drain().map(|(_, s)| s).collect();
        for session in sessions {
            if let Some(client) = session.client.get() {
                client.clone().close().await;
            }
        }
    }

    /// Runs `op` with a session; a broken cached session is replaced once.
    pub(crate) async fn with_client<T, F, Fut>(
        &self,
        conn: &ResolvedAccess,
        op: F,
    ) -> Result<T, ConnectorError>
    where
        F: Fn(SftpClient) -> Fut,
        Fut: Future<Output = Result<T, ConnectorError>>,
    {
        let client = self.client(conn).await?;
        match op(client.clone()).await {
            Err(e)
                if matches!(
                    e.kind,
                    ConnectorErrorKind::Network | ConnectorErrorKind::Protocol
                ) =>
            {
                tracing::debug!(error = %e, "sftp session broken, reconnecting");
                self.evict(conn, &client);
                let client = self.client(conn).await?;
                op(client).await
            }
            other => other,
        }
    }
}

impl SftpConnector {
    async fn list_with(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Option<Arc<dyn ListingObserver>>,
    ) -> Result<FileListing, ConnectorError> {
        let (include, exclude, options) = engine_filter(filter);
        let ignore = IgnoreCollector::for_filter(filter);
        let progress = ScanBridge::sink(observer, None);
        let listing = cancellable(
            cancel,
            self.with_client(conn, |client| {
                let (include, exclude) = (include.clone(), exclude.clone());
                // A retry after a broken session starts again with fresh rules.
                let hooks = hooks(ignore.as_ref().map(|c| c.restart()), progress.clone());
                async move {
                    client
                        .list_walking(root.as_str(), &include, &exclude, options, hooks)
                        .await
                        .map_err(map_engine_error)
                }
            }),
        )
        .await?;
        Ok(into_listing(listing, root.as_str(), ignore.as_ref()))
    }
}

#[async_trait]
impl FileSource for SftpConnector {
    async fn prefetch(
        &self,
        conn: &ResolvedAccess,
        files: &[RemoteEntry],
        cancel: &CancellationToken,
    ) -> Result<HashMap<String, Vec<u8>>, ConnectorError> {
        let paths: Vec<_> = files
            .iter()
            .filter(|file| file.size <= sftp::SMALL_FILE_LIMIT)
            .map(|file| file.path.as_str())
            .collect();
        if paths.is_empty() {
            return Ok(HashMap::new());
        }
        cancellable(cancel, async {
            let client = self.client(conn).await?;
            client.prefetch_small(&paths).await.map_err(|error| {
                if error.is_transient() {
                    self.evict(conn, &client);
                }
                map_engine_error(error)
            })
        })
        .await
    }

    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Sftp
    }

    async fn list(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
    ) -> Result<FileListing, ConnectorError> {
        self.list_with(conn, root, filter, cancel, None).await
    }

    async fn list_observed(
        &self,
        conn: &ResolvedAccess,
        root: &RemotePath,
        filter: &FileFilter,
        cancel: &CancellationToken,
        observer: Arc<dyn ListingObserver>,
    ) -> Result<FileListing, ConnectorError> {
        self.list_with(conn, root, filter, cancel, Some(observer))
            .await
    }

    async fn read_dir(
        &self,
        conn: &ResolvedAccess,
        path: &RemotePath,
    ) -> Result<Vec<RemoteEntry>, ConnectorError> {
        let listing = self
            .with_client(conn, |client| async move {
                client
                    .list_detailed(path.as_str(), &[], &one_level(), Default::default())
                    .await
                    .map_err(map_engine_error)
            })
            .await?;
        Ok(listing.entries.into_iter().map(to_port_entry).collect())
    }

    async fn open(
        &self,
        conn: &ResolvedAccess,
        path: &str,
    ) -> Result<Box<dyn AsyncRead + Unpin + Send>, ConnectorError> {
        let reader = self
            .with_client(conn, |client| async move {
                client.open(path).await.map_err(map_engine_error)
            })
            .await?;
        Ok(Box::new(TokioRead(reader)))
    }
}

#[async_trait]
impl AccessTester for SftpConnector {
    fn supports(&self, access: AccessKind) -> bool {
        access == AccessKind::Sftp
    }

    async fn test(&self, conn: &ResolvedAccess) -> Result<AccessTestReport, ConnectorError> {
        let info = conn_info(conn, HostKeyPolicy::TrustOnFirstUse)?;
        // An unconfirmed bastion stops the test before the target is reached: report its key
        // first, then the test is repeated (the target still has its own TOFU).
        let unconfirmed_is_jump = info
            .jump
            .as_ref()
            .is_some_and(|j| j.expected_host_key.is_none());
        let probe = with_timeout(conn.connect_timeout, "sftp", async {
            sftp::probe(&info).await.map_err(map_engine_error)
        })
        .await;
        let probe = match probe {
            Err(e) if unconfirmed_is_jump && e.kind == ConnectorErrorKind::HostKeyUnknown => {
                if let Some(key) = e.presented_key {
                    return Ok(AccessTestReport::unconfirmed_jump(0, key));
                }
                return Err(e);
            }
            other => other?,
        };
        Ok(AccessTestReport {
            latency_ms: u32::try_from(probe.latency.as_millis()).unwrap_or(u32::MAX),
            server_version: Some(probe.banner).filter(|b| !b.is_empty()),
            host_key: HostKeyFingerprint::new(&probe.host_key_fingerprint).ok(),
            authenticated: true,
            jump: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::inventory::{Host, KeyFilePath, Port, SecretRef, SftpJump, Username};
    use secrecy::{ExposeSecret, SecretString};

    use super::*;

    const FP: &str = "SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s";

    fn resolved(
        auth: SshAuth,
        host_key: Option<&str>,
        secrets: Vec<(SecretRef, SecretString)>,
    ) -> ResolvedAccess {
        ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            Access::Sftp {
                port: Port::new(1).unwrap(),
                user: Username::new("deploy").unwrap(),
                auth,
                host_key: host_key.map(|k| HostKeyFingerprint::new(k).unwrap()),
                jump: None,
            },
            Duration::from_secs(5),
            secrets,
        )
    }

    #[test]
    fn backups_require_a_trusted_host_key() {
        let reference = SecretRef::new("arka/web/sftp").unwrap();
        let conn = resolved(
            SshAuth::Password(reference.clone()),
            None,
            vec![(reference, SecretString::from("pw"))],
        );
        let err = conn_info(&conn, HostKeyPolicy::RequireTrusted).unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
        let info = conn_info(&conn, HostKeyPolicy::TrustOnFirstUse).unwrap();
        assert_eq!(info.expected_host_key, None);
        assert!(matches!(info.auth, SftpAuth::Password(ref p) if p.expose_secret() == "pw"));
    }

    #[test]
    fn a_jump_resolves_its_own_login_and_tofu_key() {
        let target_ref = SecretRef::new("arka/web/sftp").unwrap();
        let jump_ref = SecretRef::new("arka/web/jump").unwrap();
        let jump = SftpJump::new(
            Host::parse("bastion.example.com").unwrap(),
            Port::new(2222).unwrap(),
            Username::new("jump").unwrap(),
            SshAuth::Password(jump_ref.clone()),
            None,
        );
        let conn = ResolvedAccess::new(
            ServerId::new(),
            Host::parse("127.0.0.1").unwrap(),
            Access::Sftp {
                port: Port::new(22).unwrap(),
                user: Username::new("deploy").unwrap(),
                auth: SshAuth::Password(target_ref.clone()),
                host_key: Some(HostKeyFingerprint::new(FP).unwrap()),
                jump: Some(jump),
            },
            Duration::from_secs(5),
            vec![
                (target_ref, SecretString::from("pw")),
                (jump_ref, SecretString::from("jump-pw")),
            ],
        );
        // The target key is trusted, but the bastion's is not: a backup must not start.
        let err = conn_info(&conn, HostKeyPolicy::RequireTrusted).unwrap_err();
        assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
        // The test reports the bastion first.
        let info = conn_info(&conn, HostKeyPolicy::TrustOnFirstUse).unwrap();
        let j = info.jump.as_ref().expect("the jump resolves");
        assert_eq!(
            (j.host.as_str(), j.port, j.user.as_str()),
            ("bastion.example.com", 2222, "jump")
        );
        assert_eq!(j.expected_host_key, None);
        assert!(matches!(j.auth, SftpAuth::Password(ref p) if p.expose_secret() == "jump-pw"));
        assert_eq!(info.expected_host_key.as_deref(), Some(FP));
    }

    #[test]
    fn private_keys_expand_home_and_resolve_the_passphrase() {
        let reference = SecretRef::new("arka/web/key").unwrap();
        let conn = resolved(
            SshAuth::PrivateKey {
                path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                passphrase: Some(reference.clone()),
            },
            Some(FP),
            vec![(reference, SecretString::from("phrase"))],
        );
        let info = conn_info(&conn, HostKeyPolicy::RequireTrusted).unwrap();
        assert_eq!(info.expected_host_key.as_deref(), Some(FP));
        let SftpAuth::PrivateKey { path, passphrase } = info.auth else {
            panic!("expected a key");
        };
        assert!(path.ends_with(".ssh/id_ed25519") && !path.starts_with("~"));
        assert_eq!(passphrase.unwrap().expose_secret(), "phrase");
    }

    #[tokio::test]
    async fn unknown_host_key_is_refused_before_connecting() {
        let reference = SecretRef::new("arka/web/sftp").unwrap();
        let conn = resolved(
            SshAuth::Password(reference.clone()),
            None,
            vec![(reference, SecretString::from("pw"))],
        );
        let err = SftpConnector::new()
            .open(&conn, "/etc/hosts")
            .await
            .err()
            .unwrap();
        assert_eq!(err.kind, ConnectorErrorKind::HostKeyUnknown);
        // The tester connects anyway (TOFU): nothing listens on port 1.
        let err = SftpConnector::new().test(&conn).await.unwrap_err();
        assert!(err.is_transient(), "{err:?}");
    }
}
