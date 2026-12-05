//! Primitive inputs of the commands (what the UI sends), parsed into value objects.

use std::num::NonZeroU32;
use std::time::Duration;

use arka_domain::DomainError;
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, FtpSecurity, Host, HostKeyFingerprint, KeyFilePath,
    LocalFolder, MonitoringMode, Port, SecretRef, SftpJump, SocketPath, SshAuth, SshLogin,
    SshTunnel, TlsMode, TunnelHost, TunnelLogin, Username,
};
use arka_domain::shared::{ByteSize, ServerId};
use arka_domain::storage::{RelativePath, VolumeUuid};
use arka_domain::tasks::{
    BackupOptions, CompressionLevel, CompressionMethod, CronExpr, DbName, Gfs, Glob, MisfirePolicy,
    PlanTarget, PlanTargets, RemotePath, RetentionPolicy, Schedule, ScheduleInterval, Source,
    TableFilter, TableName, TableSelection, TargetRole, VolumeRef,
};
use secrecy::{ExposeSecret, SecretString};

use crate::dto::AccessKindDto;
use crate::error::AppError;

/// TLS of a database access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum TlsModeInput {
    Disabled,
    #[default]
    Preferred,
    Required,
    VerifyIdentity,
}

impl From<TlsModeInput> for TlsMode {
    fn from(t: TlsModeInput) -> Self {
        match t {
            TlsModeInput::Disabled => Self::Disabled,
            TlsModeInput::Preferred => Self::Preferred,
            TlsModeInput::Required => Self::Required,
            TlsModeInput::VerifyIdentity => Self::VerifyIdentity,
        }
    }
}

/// SSH authentication. A `None` secret keeps the stored one (when editing).
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(
        tag = "method",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum SshAuthInput {
    Password {
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        password: Option<SecretString>,
    },
    PrivateKey {
        key_path: String,
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        passphrase: Option<SecretString>,
    },
}

/// FTP security as typed in the wizard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum FtpSecurityInput {
    /// Without TLS: allowed, with a warning (open lock).
    Plain,
    #[default]
    ExplicitTls,
    ImplicitTls,
}

impl From<FtpSecurityInput> for FtpSecurity {
    fn from(s: FtpSecurityInput) -> Self {
        match s {
            FtpSecurityInput::Plain => Self::Plain,
            FtpSecurityInput::ExplicitTls => Self::ExplicitTls,
            FtpSecurityInput::ImplicitTls => Self::ImplicitTls,
        }
    }
}

/// The SSH tunnel of a database access (SDD §6.2). Its own host key is trusted with
/// `TrustHostKey` after a `TestAccess`, like an SFTP one.
///
/// - `sameServer`: SSH goes to the server itself (`host` is ignored); otherwise to the bastion
///   `host` (the only shape older clients send).
/// - `useSftpCredentials` (only with `sameServer`): log in with the SFTP access of the server
///   (`user` and `auth` are ignored); otherwise its own `user` and `auth`.
/// - `dbHost`: the database host as seen from the SSH host (empty: `127.0.0.1` through the
///   server itself, the server's host through a bastion).
#[derive(Debug, Clone, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SshTunnelInput {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub same_server: bool,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub host: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub port: Option<u16>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub use_sftp_credentials: bool,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub user: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub auth: Option<SshAuthInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub db_host: Option<String>,
}

/// The bastion an SFTP access jumps through (`ProxyJump`, SDD §6.2). Its own host key is
/// trusted with `TrustHostKey` (`jump: true`) after a `TestAccess`, like a tunnel's.
#[derive(Debug, Clone, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SftpJumpInput {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub host: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub port: Option<u16>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub user: Option<String>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub auth: Option<SshAuthInput>,
}

/// An access as typed in the server wizard. Secrets are only [`SecretString`]s: they go
/// straight to the keychain and the server keeps `SecretRef`s.
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "lowercase",
        rename_all_fields = "camelCase"
    )
)]
pub enum AccessInput {
    Mysql {
        /// Log in with the user and password of this other access of the server (SFTP, or
        /// FTP): a reference to its keychain item, not a copy. `password` is then ignored.
        #[cfg_attr(feature = "ipc", serde(default))]
        login_from: Option<AccessKindDto>,
        #[cfg_attr(feature = "ipc", serde(default))]
        port: Option<u16>,
        user: String,
        /// Required when the access is new; `None` keeps the stored password when editing.
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        password: Option<SecretString>,
        #[cfg_attr(feature = "ipc", serde(default))]
        tls: Option<TlsModeInput>,
        /// `None`: the database is reached directly.
        #[cfg_attr(feature = "ipc", serde(default))]
        tunnel: Option<SshTunnelInput>,
    },
    Postgres {
        /// Log in with the user and password of this other access of the server (SFTP, or
        /// FTP): a reference to its keychain item, not a copy. `password` is then ignored.
        #[cfg_attr(feature = "ipc", serde(default))]
        login_from: Option<AccessKindDto>,
        #[cfg_attr(feature = "ipc", serde(default))]
        port: Option<u16>,
        user: String,
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        password: Option<SecretString>,
        #[cfg_attr(feature = "ipc", serde(default))]
        tls: Option<TlsModeInput>,
        #[cfg_attr(feature = "ipc", serde(default))]
        tunnel: Option<SshTunnelInput>,
    },
    Sftp {
        #[cfg_attr(feature = "ipc", serde(default))]
        port: Option<u16>,
        user: String,
        auth: SshAuthInput,
        /// The bastion it jumps through; `None` reaches the server directly.
        #[cfg_attr(feature = "ipc", serde(default))]
        jump: Option<SftpJumpInput>,
    },
    Ftp {
        /// Log in with the user and password of this other access of the server (SFTP, or
        /// FTP): a reference to its keychain item, not a copy. `password` is then ignored.
        #[cfg_attr(feature = "ipc", serde(default))]
        login_from: Option<AccessKindDto>,
        /// Default: 21, or 990 with implicit TLS.
        #[cfg_attr(feature = "ipc", serde(default))]
        port: Option<u16>,
        user: String,
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        password: Option<SecretString>,
        #[cfg_attr(feature = "ipc", serde(default))]
        security: Option<FtpSecurityInput>,
    },
    /// `folder`: where the task wizard and the file explorer of the server start (none
    /// when absent).
    Local {
        #[cfg_attr(feature = "ipc", serde(default))]
        folder: Option<LocalFolderInput>,
    },
    /// The Docker engine (read-only, Containers tab).
    Docker {
        transport: DockerTransportInput,
        /// `None`: keep the stored mode (`OnDemand` for a new access).
        #[cfg_attr(feature = "ipc", serde(default))]
        monitoring: Option<crate::containers::dto::MonitoringModeDto>,
    },
    /// MongoDB (RF-56). `tls`: `disabled`, `required` (no certificate check) or
    /// `verifyIdentity`; `preferred` counts as `disabled` (the tools have no "prefer").
    Mongo {
        /// Log in with the user and password of this other access of the server (SFTP, or
        /// FTP): a reference to its keychain item, not a copy. `password` is then ignored.
        #[cfg_attr(feature = "ipc", serde(default))]
        login_from: Option<AccessKindDto>,
        #[cfg_attr(feature = "ipc", serde(default))]
        port: Option<u16>,
        user: String,
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        password: Option<SecretString>,
        #[cfg_attr(feature = "ipc", serde(default))]
        tls: Option<TlsModeInput>,
        #[cfg_attr(feature = "ipc", serde(default))]
        tunnel: Option<SshTunnelInput>,
        /// `--authenticationDatabase` (default `admin`).
        #[cfg_attr(feature = "ipc", serde(default))]
        auth_source: Option<String>,
    },
    /// Redis (RF-57). Without a user, `requirepass`; without a password, no `AUTH`.
    Redis {
        /// Log in with the user and password of this other access of the server (SFTP, or
        /// FTP): a reference to its keychain item, not a copy. `password` is then ignored.
        #[cfg_attr(feature = "ipc", serde(default))]
        login_from: Option<AccessKindDto>,
        #[cfg_attr(feature = "ipc", serde(default))]
        port: Option<u16>,
        #[cfg_attr(feature = "ipc", serde(default))]
        user: Option<String>,
        /// `None` keeps the stored password when editing (and means "none" for a new
        /// access); `Some("")` removes it.
        #[cfg_attr(feature = "ipc", serde(default), specta(type = Option<String>))]
        password: Option<SecretString>,
        /// `ssh` (the SFTP login of the server) or `network` (`redis-cli --rdb`).
        copy: RedisCopyInput,
    },
}

/// How the RDB of Redis is copied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum RedisCopyInput {
    Ssh,
    Network,
}

/// How the Docker access travels, as typed in the editor.
#[derive(Debug, Clone)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Deserialize, specta::Type),
    serde(tag = "via", rename_all = "camelCase", rename_all_fields = "camelCase")
)]
pub enum DockerTransportInput {
    /// Its own SSH login (accessing the socket is `root` on the server).
    Ssh {
        #[cfg_attr(feature = "ipc", serde(default))]
        port: Option<u16>,
        user: String,
        auth: SshAuthInput,
        /// Default `/var/run/docker.sock`.
        #[cfg_attr(feature = "ipc", serde(default))]
        socket: Option<String>,
    },
    /// "Usar las credenciales SFTP" (the server must have an SFTP access).
    Sftp {
        #[cfg_attr(feature = "ipc", serde(default))]
        socket: Option<String>,
    },
    /// The Docker of this Mac.
    Local {
        #[cfg_attr(feature = "ipc", serde(default))]
        socket: Option<String>,
    },
}

fn docker_socket(raw: Option<&String>) -> Result<SocketPath, AppError> {
    Ok(raw
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(SocketPath::new)
        .transpose()?
        .unwrap_or_else(SocketPath::standard))
}

/// A validated access plus the secrets to store in the keychain.
pub(crate) struct AccessDraft {
    pub access: Access,
    pub secrets: Vec<(SecretRef, SecretString)>,
}

fn missing_secret(field: &'static str) -> AppError {
    DomainError::InvalidValue {
        field,
        reason: "is required".to_owned(),
    }
    .into()
}

fn secret_ref(server: ServerId, kind: AccessKind, purpose: &str) -> Result<SecretRef, AppError> {
    Ok(SecretRef::new(format!("arka/{server}/{kind}/{purpose}"))?)
}

fn port(raw: Option<u16>, default: Port) -> Result<Port, AppError> {
    raw.map_or(Ok(default), |p| Port::new(p).map_err(Into::into))
}

/// The SSH authentication of an SFTP access or of a tunnel. `old` is the stored one (its
/// secret references are kept); `purpose` prefixes the new references (`""`, `"tunnel-"`).
fn ssh_auth(
    input: &SshAuthInput,
    old: Option<&SshAuth>,
    server: ServerId,
    kind: AccessKind,
    purpose: &str,
    secrets: &mut Vec<(SecretRef, SecretString)>,
) -> Result<SshAuth, AppError> {
    Ok(match input {
        SshAuthInput::Password { password } => {
            let (reference, had_secret) = match old {
                Some(SshAuth::Password(r)) => (r.clone(), true),
                _ => (
                    secret_ref(server, kind, &format!("{purpose}password"))?,
                    false,
                ),
            };
            match password {
                Some(pw) => secrets.push((reference.clone(), pw.clone())),
                None if had_secret => {}
                None => return Err(missing_secret("password")),
            }
            SshAuth::Password(reference)
        }
        SshAuthInput::PrivateKey {
            key_path,
            passphrase,
        } => {
            let old_passphrase = match old {
                Some(SshAuth::PrivateKey { passphrase, .. }) => passphrase.clone(),
                _ => None,
            };
            let passphrase = match passphrase {
                Some(secret) => {
                    let reference = match old_passphrase {
                        Some(r) => r,
                        None => secret_ref(server, kind, &format!("{purpose}passphrase"))?,
                    };
                    secrets.push((reference.clone(), secret.clone()));
                    Some(reference)
                }
                None => old_passphrase,
            };
            SshAuth::PrivateKey {
                path: KeyFilePath::new(key_path)?,
                passphrase,
            }
        }
    })
}

fn check_ssh_auth(auth: &SshAuthInput) -> Result<(), AppError> {
    if let SshAuthInput::PrivateKey { key_path, .. } = auth {
        KeyFilePath::new(key_path)?;
    }
    Ok(())
}

impl SshTunnelInput {
    fn missing(field: &'static str) -> AppError {
        AppError::Validation(arka_domain::DomainError::InvalidValue {
            field,
            reason: "is required".to_owned(),
        })
    }

    fn via(&self) -> Result<TunnelHost, AppError> {
        if self.same_server {
            return Ok(TunnelHost::SameServer);
        }
        let host = self
            .host
            .as_deref()
            .filter(|h| !h.trim().is_empty())
            .ok_or_else(|| Self::missing("tunnel.host"))?;
        Ok(TunnelHost::Bastion(Host::parse(host)?))
    }

    fn db_host(&self) -> Result<Option<Host>, AppError> {
        Ok(self
            .db_host
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(Host::parse)
            .transpose()?)
    }

    fn check(&self) -> Result<(), AppError> {
        let via = self.via()?;
        self.db_host()?;
        if self.use_sftp_credentials {
            // Checked again by the domain (`SshTunnel::build`): a bastion has no SFTP login.
            if via != TunnelHost::SameServer {
                return Err(AppError::Validation(
                    arka_domain::DomainError::InvalidValue {
                        field: "tunnel",
                        reason: "the SFTP credentials can only tunnel through the server itself"
                            .to_owned(),
                    },
                ));
            }
            return Ok(());
        }
        port(self.port, Port::SSH)?;
        Username::new(
            self.user
                .as_deref()
                .ok_or_else(|| Self::missing("tunnel.user"))?,
        )?;
        check_ssh_auth(
            self.auth
                .as_ref()
                .ok_or_else(|| Self::missing("tunnel.auth"))?,
        )
    }

    /// The tunnel for `server`. `old` is the stored one: its secret references are kept, and
    /// its trusted host key too while the SSH host (server itself or the same bastion) and port
    /// do not change.
    fn build(
        &self,
        server: ServerId,
        kind: AccessKind,
        old: Option<&SshTunnel>,
        secrets: &mut Vec<(SecretRef, SecretString)>,
    ) -> Result<SshTunnel, AppError> {
        let via = self.via()?;
        let login = if self.use_sftp_credentials {
            TunnelLogin::SftpCredentials
        } else {
            let old_login = old.and_then(|t| match t.login() {
                TunnelLogin::Own(l) => Some(l),
                TunnelLogin::SftpCredentials => None,
            });
            let new_port = port(self.port, Port::SSH)?;
            let host_key = old
                .filter(|t| *t.via() == via)
                .and(old_login)
                .filter(|l| l.port == new_port)
                .and_then(|l| l.host_key.clone());
            let auth = ssh_auth(
                self.auth
                    .as_ref()
                    .ok_or_else(|| Self::missing("tunnel.auth"))?,
                old_login.map(|l| &l.auth),
                server,
                kind,
                "tunnel-",
                secrets,
            )?;
            TunnelLogin::Own(SshLogin {
                port: new_port,
                user: Username::new(
                    self.user
                        .as_deref()
                        .ok_or_else(|| Self::missing("tunnel.user"))?,
                )?,
                auth,
                host_key,
            })
        };
        Ok(SshTunnel::build(via, login, self.db_host()?)?)
    }
}

impl SftpJumpInput {
    fn missing(field: &'static str) -> AppError {
        AppError::Validation(DomainError::InvalidValue {
            field,
            reason: "is required".to_owned(),
        })
    }

    fn host(&self) -> Result<Host, AppError> {
        let host = self
            .host
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .ok_or_else(|| Self::missing("jump.host"))?;
        Ok(Host::parse(host)?)
    }

    fn user(&self) -> Result<Username, AppError> {
        Username::new(
            self.user
                .as_deref()
                .map(str::trim)
                .filter(|u| !u.is_empty())
                .ok_or_else(|| Self::missing("jump.user"))?,
        )
        .map_err(Into::into)
    }

    /// Syntactic validation (no secrets required).
    fn check(&self) -> Result<(), AppError> {
        self.host()?;
        port(self.port, Port::SSH)?;
        self.user()?;
        check_ssh_auth(
            self.auth
                .as_ref()
                .ok_or_else(|| Self::missing("jump.auth"))?,
        )
    }

    /// The jump for `server`. `old` is the stored one: its secret references are kept, and its
    /// trusted host key too while the bastion and its port do not change.
    fn build(
        &self,
        server: ServerId,
        old: Option<&SftpJump>,
        secrets: &mut Vec<(SecretRef, SecretString)>,
    ) -> Result<SftpJump, AppError> {
        let host = self.host()?;
        let new_port = port(self.port, Port::SSH)?;
        let old_endpoint = old.and_then(SftpJump::endpoint);
        let old_auth = old_endpoint.map(|e| e.auth);
        let host_key = old_endpoint
            .filter(|e| *e.host == host && e.port == new_port)
            .and_then(|e| e.host_key.cloned());
        let auth = ssh_auth(
            self.auth
                .as_ref()
                .ok_or_else(|| Self::missing("jump.auth"))?,
            old_auth,
            server,
            AccessKind::Sftp,
            "jump-",
            secrets,
        )?;
        Ok(SftpJump::new(host, new_port, self.user()?, auth, host_key))
    }
}

/// The fields shared by the MySQL and PostgreSQL accesses.
struct DbDraft {
    port: Port,
    user: Username,
    secret: SecretRef,
    tls: TlsMode,
    tunnel: Option<SshTunnel>,
    /// The pinned TLS certificate, kept while it still names the same server and port and the
    /// connection still pins it (SDD §16).
    certificate: Option<HostKeyFingerprint>,
}

/// Whether a login is borrowed now (`loginFrom`) or the stored one was (SDD §6.2).
#[derive(Debug, Clone, Copy)]
struct Shared {
    borrowing: bool,
    stored_is_shared: bool,
}

#[allow(clippy::too_many_arguments)]
fn build_db(
    server: ServerId,
    kind: AccessKind,
    default_port: Port,
    existing: Option<&Access>,
    p: Option<u16>,
    user: &str,
    password: Option<&SecretString>,
    tls: Option<TlsModeInput>,
    tunnel: Option<&SshTunnelInput>,
    shared: Shared,
    secrets: &mut Vec<(SecretRef, SecretString)>,
) -> Result<DbDraft, AppError> {
    let stored = existing.filter(|a| a.kind() == kind);
    let old_certificate = stored.and_then(Access::database_certificate).cloned();
    let old_port = stored.and_then(Access::port);
    let (old_secret, old_tunnel) = match stored {
        Some(
            Access::MySql { secret, tunnel, .. }
            | Access::Postgres { secret, tunnel, .. }
            | Access::Mongo { secret, tunnel, .. },
        ) => (
            (!shared.stored_is_shared).then(|| secret.clone()),
            tunnel.as_ref(),
        ),
        _ => (None, None),
    };
    let reference = match &old_secret {
        Some(r) => r.clone(),
        None => secret_ref(server, kind, "password")?,
    };
    match password {
        Some(pw) => secrets.push((reference.clone(), pw.clone())),
        None if old_secret.is_some() || shared.borrowing => {}
        None => return Err(missing_secret("password")),
    }
    let tunnel = tunnel
        .map(|t| t.build(server, kind, old_tunnel, secrets))
        .transpose()?;
    let new_port = port(p, default_port)?;
    let tls: TlsMode = tls.unwrap_or_default().into();
    let certificate = old_certificate.filter(|_| {
        tunnel.is_none()
            && old_port == Some(new_port)
            && matches!(tls, TlsMode::Preferred | TlsMode::Required)
    });
    Ok(DbDraft {
        port: new_port,
        user: Username::new(user)?,
        secret: reference,
        tls,
        tunnel,
        certificate,
    })
}

impl AccessInput {
    #[must_use]
    pub const fn kind(&self) -> AccessKind {
        match self {
            Self::Mysql { .. } => AccessKind::MySql,
            Self::Postgres { .. } => AccessKind::Postgres,
            Self::Sftp { .. } => AccessKind::Sftp,
            Self::Ftp { .. } => AccessKind::Ftp,
            Self::Local { .. } => AccessKind::Local,
            Self::Docker { .. } => AccessKind::Docker,
            Self::Mongo { .. } => AccessKind::Mongo,
            Self::Redis { .. } => AccessKind::Redis,
        }
    }

    /// Syntactic validation (no secrets required).
    pub fn check(&self) -> Result<(), AppError> {
        match self {
            Self::Mysql {
                port: p,
                user,
                tunnel,
                ..
            }
            | Self::Postgres {
                port: p,
                user,
                tunnel,
                ..
            } => {
                port(*p, Port::MYSQL)?;
                Username::new(user)?;
                if let Some(t) = tunnel {
                    t.check()?;
                }
            }
            Self::Sftp {
                port: p,
                user,
                auth,
                jump,
            } => {
                port(*p, Port::SSH)?;
                Username::new(user)?;
                check_ssh_auth(auth)?;
                if let Some(j) = jump {
                    j.check()?;
                }
            }
            Self::Ftp { port: p, user, .. } => {
                port(*p, Port::FTP)?;
                Username::new(user)?;
            }
            Self::Docker { transport, .. } => match transport {
                DockerTransportInput::Ssh {
                    port: p,
                    user,
                    auth,
                    socket,
                } => {
                    port(*p, Port::SSH)?;
                    Username::new(user)?;
                    check_ssh_auth(auth)?;
                    docker_socket(socket.as_ref())?;
                }
                DockerTransportInput::Sftp { socket } | DockerTransportInput::Local { socket } => {
                    docker_socket(socket.as_ref())?;
                }
            },
            Self::Mongo {
                port: p,
                user,
                tunnel,
                auth_source,
                ..
            } => {
                port(*p, Port::MONGO)?;
                Username::new(user)?;
                if let Some(t) = tunnel {
                    t.check()?;
                }
                if let Some(a) = auth_source.as_deref().filter(|a| !a.trim().is_empty()) {
                    DbName::new(a)?;
                }
            }
            Self::Redis { port: p, user, .. } => {
                port(*p, Port::REDIS)?;
                if let Some(u) = user.as_deref().filter(|u| !u.trim().is_empty()) {
                    Username::new(u)?;
                }
            }
            Self::Local { folder } => {
                if let Some(folder) = folder {
                    folder.parse()?;
                }
            }
        }
        Ok(())
    }

    /// The access whose user and password this one uses (`loginFrom`), if any.
    #[must_use]
    pub fn login_from(&self) -> Option<AccessKind> {
        match self {
            Self::Mysql { login_from, .. }
            | Self::Postgres { login_from, .. }
            | Self::Ftp { login_from, .. }
            | Self::Mongo { login_from, .. }
            | Self::Redis { login_from, .. } => login_from.map(AccessKind::from),
            _ => None,
        }
    }

    /// Reaches only this computer (`Local`, the Docker of this Mac): see `Host::of_server`.
    #[must_use]
    pub const fn is_on_this_machine(&self) -> bool {
        matches!(
            self,
            Self::Local { .. }
                | Self::Docker {
                    transport: DockerTransportInput::Local { .. },
                    ..
                }
        )
    }

    /// Builds the domain access for `server`. `existing` is the stored access of the same
    /// kind (when editing): its secret references and trusted host key are kept, and a `None`
    /// secret keeps the stored secret.
    pub(crate) fn build(
        &self,
        server: ServerId,
        existing: Option<&Access>,
    ) -> Result<AccessDraft, AppError> {
        self.build_with(server, existing, false)
    }

    /// [`Self::build`] where `stored_is_shared` says that the stored password of `existing` is
    /// the one of another access (it borrowed its login): it is never kept nor overwritten.
    /// With `loginFrom`, no password is needed: `Server::borrow_login` sets the shared one.
    pub(crate) fn build_with(
        &self,
        server: ServerId,
        existing: Option<&Access>,
        stored_is_shared: bool,
    ) -> Result<AccessDraft, AppError> {
        let borrowing = self.login_from().is_some();
        let own = |secret: &SecretRef| (!stored_is_shared).then(|| secret.clone());
        let mut secrets = Vec::new();
        let access = match self {
            Self::Mysql {
                port: p,
                user,
                password,
                tls,
                tunnel,
                ..
            } => {
                let d = build_db(
                    server,
                    AccessKind::MySql,
                    Port::MYSQL,
                    existing,
                    *p,
                    user,
                    password.as_ref().filter(|_| !borrowing),
                    *tls,
                    tunnel.as_ref(),
                    Shared {
                        borrowing,
                        stored_is_shared,
                    },
                    &mut secrets,
                )?;
                Access::MySql {
                    port: d.port,
                    user: d.user,
                    secret: d.secret,
                    tls: d.tls,
                    tunnel: d.tunnel,
                    certificate: d.certificate,
                }
            }
            Self::Postgres {
                port: p,
                user,
                password,
                tls,
                tunnel,
                ..
            } => {
                let d = build_db(
                    server,
                    AccessKind::Postgres,
                    Port::POSTGRES,
                    existing,
                    *p,
                    user,
                    password.as_ref().filter(|_| !borrowing),
                    *tls,
                    tunnel.as_ref(),
                    Shared {
                        borrowing,
                        stored_is_shared,
                    },
                    &mut secrets,
                )?;
                Access::Postgres {
                    port: d.port,
                    user: d.user,
                    secret: d.secret,
                    tls: d.tls,
                    tunnel: d.tunnel,
                    certificate: d.certificate,
                }
            }
            Self::Sftp {
                port: p,
                user,
                auth,
                jump,
            } => {
                let new_port = port(*p, Port::SSH)?;
                let (old_auth, host_key, old_jump) = match existing {
                    // The trusted host key belongs to the old port: a new port resets it.
                    Some(Access::Sftp {
                        auth,
                        host_key,
                        port: old_port,
                        jump,
                        ..
                    }) => (
                        Some(auth),
                        host_key.clone().filter(|_| *old_port == new_port),
                        jump.as_ref(),
                    ),
                    _ => (None, None, None),
                };
                let auth = ssh_auth(auth, old_auth, server, AccessKind::Sftp, "", &mut secrets)?;
                let jump = jump
                    .as_ref()
                    .map(|j| j.build(server, old_jump, &mut secrets))
                    .transpose()?;
                Access::Sftp {
                    port: new_port,
                    user: Username::new(user)?,
                    auth,
                    host_key,
                    jump,
                }
            }
            Self::Ftp {
                port: p,
                user,
                password,
                security,
                ..
            } => {
                let security: FtpSecurity = security.unwrap_or_default().into();
                let default_port = if security == FtpSecurity::ImplicitTls {
                    Port::new(990)?
                } else {
                    Port::FTP
                };
                let new_port = port(*p, default_port)?;
                let (old_secret, certificate) = match existing {
                    // The trusted certificate belongs to the old port and security.
                    Some(Access::Ftp {
                        secret,
                        certificate,
                        port: old_port,
                        security: old_security,
                        ..
                    }) => (
                        own(secret),
                        certificate
                            .clone()
                            .filter(|_| *old_port == new_port && *old_security == security),
                    ),
                    _ => (None, None),
                };
                let reference = match &old_secret {
                    Some(r) => r.clone(),
                    None => secret_ref(server, AccessKind::Ftp, "password")?,
                };
                match password.as_ref().filter(|_| !borrowing) {
                    Some(pw) => secrets.push((reference.clone(), pw.clone())),
                    None if old_secret.is_some() || borrowing => {}
                    None => return Err(missing_secret("password")),
                }
                Access::Ftp {
                    port: new_port,
                    user: Username::new(user)?,
                    secret: reference,
                    security,
                    certificate: certificate.filter(|_| security != FtpSecurity::Plain),
                }
            }
            Self::Local { folder } => Access::Local {
                folder: folder.as_ref().map(LocalFolderInput::parse).transpose()?,
            },
            Self::Docker {
                transport,
                monitoring,
            } => {
                let (old_transport, old_mode) = match existing {
                    Some(Access::Docker {
                        transport,
                        monitoring,
                    }) => (Some(transport), Some(*monitoring)),
                    _ => (None, None),
                };
                let monitoring = monitoring
                    .map(MonitoringMode::from)
                    .or(old_mode)
                    .unwrap_or_default();
                let transport = match transport {
                    DockerTransportInput::Ssh {
                        port: p,
                        user,
                        auth,
                        socket,
                    } => {
                        let new_port = port(*p, Port::SSH)?;
                        // The trusted host key belongs to the old port.
                        let (old_auth, host_key) = match old_transport {
                            Some(DockerTransport::Ssh {
                                auth,
                                host_key,
                                port: old_port,
                                ..
                            }) => (
                                Some(auth),
                                host_key.clone().filter(|_| *old_port == new_port),
                            ),
                            _ => (None, None),
                        };
                        DockerTransport::Ssh {
                            port: new_port,
                            user: Username::new(user)?,
                            auth: ssh_auth(
                                auth,
                                old_auth,
                                server,
                                AccessKind::Docker,
                                "",
                                &mut secrets,
                            )?,
                            host_key,
                            socket: docker_socket(socket.as_ref())?,
                        }
                    }
                    DockerTransportInput::Sftp { socket } => DockerTransport::SftpCredentials {
                        socket: docker_socket(socket.as_ref())?,
                    },
                    DockerTransportInput::Local { socket } => DockerTransport::Local {
                        socket: docker_socket(socket.as_ref())?,
                    },
                };
                Access::Docker {
                    transport,
                    monitoring,
                }
            }
            Self::Mongo {
                port: p,
                user,
                password,
                tls,
                tunnel,
                auth_source,
                ..
            } => {
                let d = build_db(
                    server,
                    AccessKind::Mongo,
                    Port::MONGO,
                    existing,
                    *p,
                    user,
                    password.as_ref().filter(|_| !borrowing),
                    *tls,
                    tunnel.as_ref(),
                    Shared {
                        borrowing,
                        stored_is_shared,
                    },
                    &mut secrets,
                )?;
                let tls = match d.tls {
                    TlsMode::Preferred => TlsMode::Disabled,
                    other => other,
                };
                Access::Mongo {
                    port: d.port,
                    user: d.user,
                    secret: d.secret,
                    tls,
                    certificate: d.certificate.filter(|_| tls == TlsMode::Required),
                    tunnel: d.tunnel,
                    auth_source: DbName::new(
                        auth_source
                            .as_deref()
                            .map(str::trim)
                            .filter(|a| !a.is_empty())
                            .unwrap_or("admin"),
                    )?,
                }
            }
            Self::Redis {
                port: p,
                user,
                password,
                copy,
                ..
            } => {
                let old_secret = match existing {
                    Some(Access::Redis {
                        secret: Some(secret),
                        ..
                    }) => own(secret),
                    _ => None,
                };
                let secret = match password.as_ref().filter(|_| !borrowing) {
                    Some(pw) if pw.expose_secret().is_empty() => None,
                    Some(pw) => {
                        let reference = match &old_secret {
                            Some(r) => r.clone(),
                            None => secret_ref(server, AccessKind::Redis, "password")?,
                        };
                        secrets.push((reference.clone(), pw.clone()));
                        Some(reference)
                    }
                    None => old_secret,
                };
                Access::Redis {
                    port: port(*p, Port::REDIS)?,
                    user: user
                        .as_deref()
                        .map(str::trim)
                        .filter(|u| !u.is_empty())
                        .map(Username::new)
                        .transpose()?,
                    secret,
                    copy: match copy {
                        RedisCopyInput::Ssh => arka_domain::inventory::RedisCopy::SftpCredentials,
                        RedisCopyInput::Network => arka_domain::inventory::RedisCopy::Network,
                    },
                }
            }
        };
        Ok(AccessDraft { access, secrets })
    }
}

/// Parses an SSH fingerprint (`SHA256:…`).
pub(crate) fn fingerprint(raw: &str) -> Result<HostKeyFingerprint, AppError> {
    Ok(HostKeyFingerprint::new(raw)?)
}

// --- Plans ---------------------------------------------------------------------------------

/// The resource of a plan.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "kind",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum SourceInput {
    Database {
        access: AccessKindDto,
        database: String,
        /// `None`: every table.
        #[cfg_attr(feature = "ipc", serde(default))]
        tables: Option<Vec<String>>,
        /// Tables dumped without data.
        #[cfg_attr(feature = "ipc", serde(default))]
        exclude_data: Vec<String>,
        /// A database inside a Docker container (`access: docker`, RF-33). Its password is
        /// set first with `SetContainerDbCredentials`.
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        container: Option<DbContainerInput>,
        /// A SQLite database file (`access: local | sftp`, ADR-007). `database` is then its
        /// file name (it is derived from the path).
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        file: Option<SqliteFileInput>,
    },
    Files {
        access: AccessKindDto,
        root: String,
        #[cfg_attr(feature = "ipc", serde(default))]
        include: Vec<String>,
        #[cfg_attr(feature = "ipc", serde(default))]
        exclude: Vec<String>,
        #[cfg_attr(feature = "ipc", serde(default))]
        follow_symlinks: bool,
        #[cfg_attr(feature = "ipc", serde(default))]
        preserve_metadata: bool,
        /// The removable volume of a `local` source (SDD §6.3.1), as `DetectVolumes` or
        /// `ResolveVolumePath` returned it.
        #[cfg_attr(feature = "ipc", serde(default))]
        volume: Option<VolumeRefInput>,
        /// Respect the `.arkaignore` files of the source (SDD §6.3.2). On by default.
        #[cfg_attr(feature = "ipc", serde(default = "default_true"))]
        respect_arkaignore: bool,
        /// Respect its `.gitignore` files too. Off by default.
        #[cfg_attr(feature = "ipc", serde(default))]
        respect_gitignore: bool,
        /// A Docker volume (`access: docker`, RF-58); `root` may then be empty (its default
        /// mount point is used).
        #[cfg_attr(
            feature = "ipc",
            serde(default, skip_serializing_if = "Option::is_none"),
            specta(optional)
        )]
        docker_volume: Option<DockerVolumeInput>,
    },
}

/// The Docker volume of a files source (RF-58).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DockerVolumeInput {
    pub name: String,
    /// Pause the running containers that use it during the copy (always resumed).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub pause_containers: bool,
}

impl DockerVolumeInput {
    pub fn parse(&self) -> Result<arka_domain::tasks::DockerVolumeSource, AppError> {
        Ok(arka_domain::tasks::DockerVolumeSource::new(
            arka_domain::containers::DockerVolumeName::new(&self.name)?,
            self.pause_containers,
        ))
    }
}

impl From<&arka_domain::tasks::DockerVolumeSource> for DockerVolumeInput {
    fn from(v: &arka_domain::tasks::DockerVolumeSource) -> Self {
        Self {
            name: v.name().as_str().to_owned(),
            pause_containers: v.pause_containers(),
        }
    }
}

#[cfg(feature = "ipc")]
const fn default_true() -> bool {
    true
}

/// The starting folder of a `Local` access: its absolute path and, on a removable volume, the
/// volume (as `LocateVolume` describes it).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct LocalFolderInput {
    pub path: String,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub volume: Option<VolumeRefInput>,
}

impl LocalFolderInput {
    pub fn parse(&self) -> Result<LocalFolder, AppError> {
        Ok(LocalFolder::new(
            RemotePath::new(&self.path)?,
            self.volume
                .as_ref()
                .map(VolumeRefInput::parse)
                .transpose()?,
        ))
    }
}

impl From<&LocalFolder> for LocalFolderInput {
    fn from(f: &LocalFolder) -> Self {
        Self {
            path: f.path().as_str().to_owned(),
            volume: f.volume().map(VolumeRefInput::from),
        }
    }
}

/// A folder of a removable volume: its UUID, the path relative to its root and its name.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct VolumeRefInput {
    pub uuid: String,
    pub relative_root: String,
    pub label: String,
}

impl VolumeRefInput {
    pub fn parse(&self) -> Result<VolumeRef, AppError> {
        Ok(VolumeRef::new(
            VolumeUuid::new(&self.uuid)?,
            RelativePath::new(&self.relative_root)?,
            &self.label,
        )?)
    }
}

impl From<&VolumeRef> for VolumeRefInput {
    fn from(v: &VolumeRef) -> Self {
        Self {
            uuid: v.uuid().as_str().to_owned(),
            relative_root: v.relative_root().as_str().to_owned(),
            label: v.label().to_owned(),
        }
    }
}

/// A SQLite database file: its path and, on this computer, its removable volume (SDD
/// §6.3.1; `relativeRoot` is the path of the file inside the volume).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct SqliteFileInput {
    pub path: String,
    #[cfg_attr(
        feature = "ipc",
        serde(default, skip_serializing_if = "Option::is_none"),
        specta(optional)
    )]
    pub volume: Option<VolumeRefInput>,
}

impl SqliteFileInput {
    pub fn parse(&self) -> Result<arka_domain::tasks::SqliteFile, AppError> {
        Ok(arka_domain::tasks::SqliteFile::new(
            RemotePath::new(&self.path)?,
            self.volume
                .as_ref()
                .map(VolumeRefInput::parse)
                .transpose()?,
        )?)
    }
}

/// The container of a database source (RF-33).
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct DbContainerInput {
    pub name: String,
    pub engine: crate::containers::dto::ContainerDbEngineDto,
    pub user: String,
}

fn tables(names: &[String]) -> Result<Vec<TableName>, DomainError> {
    names.iter().map(TableName::new).collect()
}

fn globs(patterns: &[String]) -> Result<Vec<Glob>, DomainError> {
    patterns.iter().map(Glob::new).collect()
}

impl SourceInput {
    /// Validates the source alone (a container's keychain entry needs its server: see
    /// [`Self::parse_on`]).
    pub fn parse(&self) -> Result<Source, AppError> {
        self.parse_on(arka_domain::shared::ServerId::new())
    }

    /// The source of a plan of `server`.
    pub fn parse_on(&self, server: arka_domain::shared::ServerId) -> Result<Source, AppError> {
        let source = match self {
            Self::Database {
                access,
                database,
                tables: only,
                exclude_data,
                container,
                file,
            } => {
                let file = file.as_ref().map(SqliteFileInput::parse).transpose()?;
                let database = match &file {
                    Some(file) => file.db_name()?,
                    None => DbName::new(database)?,
                };
                Source::Database {
                    file,
                    container: container
                        .as_ref()
                        .map(|c| {
                            let name = arka_domain::containers::ContainerName::new(&c.name)?;
                            Ok::<_, AppError>(arka_domain::tasks::DbContainer::new(
                                name.clone(),
                                c.engine.into(),
                                arka_domain::inventory::Username::new(&c.user)?,
                                crate::containers::support::container_db_secret(server, &name)?,
                            ))
                        })
                        .transpose()?,
                    access: (*access).into(),
                    database,
                    selection: TableSelection::new(
                        match only {
                            None => TableFilter::All,
                            Some(list) => TableFilter::Only(tables(list)?),
                        },
                        tables(exclude_data)?,
                    )?,
                }
            }
            Self::Files {
                access,
                root,
                include,
                exclude,
                follow_symlinks,
                preserve_metadata,
                volume,
                respect_arkaignore,
                respect_gitignore,
                docker_volume,
            } => {
                let docker_volume = docker_volume
                    .as_ref()
                    .map(DockerVolumeInput::parse)
                    .transpose()?;
                let root = match &docker_volume {
                    Some(v) if root.trim().is_empty() => v.default_mountpoint()?,
                    _ => RemotePath::new(root)?,
                };
                Source::Files {
                    access: (*access).into(),
                    root,
                    include: globs(include)?,
                    exclude: globs(exclude)?,
                    follow_symlinks: *follow_symlinks,
                    preserve_metadata: *preserve_metadata,
                    volume: volume.as_ref().map(VolumeRefInput::parse).transpose()?,
                    selection: arka_domain::tasks::FileSelectionOptions::new(
                        *respect_arkaignore,
                        *respect_gitignore,
                    ),
                    docker_volume,
                }
            }
        };
        source.check_access_compatibility()?;
        Ok(source)
    }
}

/// When a plan runs.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(
        tag = "type",
        rename_all = "camelCase",
        rename_all_fields = "camelCase"
    )
)]
pub enum ScheduleInput {
    Manual,
    /// 5-field cron, evaluated in the local time zone.
    Cron {
        expr: String,
    },
    Interval {
        every_secs: u64,
    },
    /// «Al conectarlo»: when the removable volume of the source is plugged in, at most once
    /// every `min_interval_secs` (12 h by default).
    WhenConnected {
        #[cfg_attr(feature = "ipc", serde(default))]
        min_interval_secs: Option<u64>,
    },
}

impl ScheduleInput {
    pub fn parse(&self) -> Result<Schedule, AppError> {
        Ok(match self {
            Self::Manual => Schedule::Manual,
            Self::Cron { expr } => Schedule::Cron(CronExpr::new(expr)?),
            Self::Interval { every_secs } => {
                Schedule::Interval(ScheduleInterval::new(Duration::from_secs(*every_secs))?)
            }
            Self::WhenConnected { min_interval_secs } => Schedule::WhenConnected {
                min_interval: ScheduleInterval::new(
                    min_interval_secs.map_or(Schedule::DEFAULT_MIN_INTERVAL, Duration::from_secs),
                )?,
            },
        })
    }
}

/// What to do with fires missed while the Mac was off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum MisfireInput {
    #[default]
    RunOnce,
    Skip,
}

impl From<MisfireInput> for MisfirePolicy {
    fn from(m: MisfireInput) -> Self {
        match m {
            MisfireInput::RunOnce => Self::RunOnce,
            MisfireInput::Skip => Self::Skip,
        }
    }
}

/// Grandfather-father-son quotas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct GfsInput {
    pub daily: u32,
    pub weekly: u32,
    pub monthly: u32,
    pub yearly: u32,
}

/// A retention policy (SDD §7.1). No rule at all = keep everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct RetentionInput {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub keep_last: Option<u32>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub keep_within_days: Option<u32>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub gfs: Option<GfsInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub max_total_bytes: Option<u64>,
    /// `None`: the default (`Settings::default_min_keep`, or the plan's current value).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub min_keep: Option<u32>,
}

fn non_zero(field: &'static str, value: u32) -> Result<NonZeroU32, DomainError> {
    NonZeroU32::new(value).ok_or(DomainError::InvalidValue {
        field,
        reason: "must be > 0".to_owned(),
    })
}

impl RetentionInput {
    pub fn parse(&self, default_min_keep: NonZeroU32) -> Result<RetentionPolicy, AppError> {
        let keep_last = self
            .keep_last
            .map(|n| non_zero("keep_last", n))
            .transpose()?;
        let keep_within = self
            .keep_within_days
            .map(|n| non_zero("keep_within_days", n))
            .transpose()?;
        let gfs = self
            .gfs
            .map(|g| Gfs::new(g.daily, g.weekly, g.monthly, g.yearly))
            .transpose()?;
        let min_keep = self
            .min_keep
            .map(|n| non_zero("min_keep", n))
            .transpose()?
            .unwrap_or(default_min_keep);
        Ok(RetentionPolicy::new(
            keep_last,
            keep_within,
            gfs,
            self.max_total_bytes.map(ByteSize::new),
            min_keep,
        )?)
    }
}

/// Zip compression method.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum CompressionInput {
    Deflate,
    Zstd,
}

/// Options of a plan; `None` fields take the defaults (deflate 6, 10 s, no limit, 2 retries,
/// no scripts, the general run conditions).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct OptionsInput {
    #[cfg_attr(feature = "ipc", serde(default))]
    pub compression: Option<CompressionInput>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub level: Option<u8>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub connect_timeout_secs: Option<u64>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub run_timeout_secs: Option<u64>,
    #[cfg_attr(feature = "ipc", serde(default))]
    pub max_retries: Option<u8>,
    /// Scripts before and after the copy (SDD §10.12); absent: none.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub hooks: Option<crate::daily::dto::HooksInput>,
    /// Run conditions of this task (SDD §10.13); absent: the general ones.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub conditions: Option<crate::daily::dto::RunConditionsInput>,
    /// Backup mode of a files plan (ADR-013); absent: a copy per zip (on `UpdatePlan`: the
    /// mode it had).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub format: Option<VersionFormatInput>,
    /// Incremental mode only: days between full reads of every file (1–365; absent: 30).
    #[cfg_attr(feature = "ipc", serde(default))]
    pub full_read_every_days: Option<u16>,
}

/// How a plan stores its versions (ADR-013).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum VersionFormatInput {
    /// A self-contained zip per version.
    Zip,
    /// Incremental and deduplicated.
    Dedup,
}

impl OptionsInput {
    /// The options; the mode (and its full read) of `current` when the input says nothing
    /// about it (an edit that does not know the mode keeps it).
    pub fn parse_keeping(&self, current: &BackupOptions) -> Result<BackupOptions, AppError> {
        if self.format.is_some() {
            return self.parse();
        }
        Ok(self
            .parse()?
            .with_format(current.format(), current.full_read_every())?)
    }

    pub fn parse(&self) -> Result<BackupOptions, AppError> {
        let format = match self.format {
            None | Some(VersionFormatInput::Zip) => arka_domain::shared::VersionFormat::Zip,
            Some(VersionFormatInput::Dedup) => arka_domain::shared::VersionFormat::Dedup,
        };
        let full_read = match format {
            arka_domain::shared::VersionFormat::Dedup => Some(
                self.full_read_every_days
                    .map(arka_domain::tasks::FullReadInterval::new)
                    .transpose()?
                    .unwrap_or_default(),
            ),
            arka_domain::shared::VersionFormat::Zip => self
                .full_read_every_days
                .map(arka_domain::tasks::FullReadInterval::new)
                .transpose()?,
        };
        Ok(self.parse_zip()?.with_format(format, full_read)?)
    }

    fn parse_zip(&self) -> Result<BackupOptions, AppError> {
        let defaults = BackupOptions::default();
        Ok(BackupOptions::new(
            match self.compression {
                None => defaults.compression(),
                Some(CompressionInput::Deflate) => CompressionMethod::Deflate,
                Some(CompressionInput::Zstd) => CompressionMethod::Zstd,
            },
            self.level
                .map(CompressionLevel::new)
                .transpose()?
                .unwrap_or(defaults.level()),
            self.connect_timeout_secs
                .map_or(defaults.connect_timeout(), Duration::from_secs),
            self.run_timeout_secs
                .map(Duration::from_secs)
                .or(defaults.run_timeout()),
            self.max_retries.unwrap_or(defaults.max_retries()),
        )?
        .with_hooks(
            self.hooks
                .as_ref()
                .map(crate::daily::dto::HooksInput::parse)
                .transpose()?
                .unwrap_or_default(),
        )
        .with_conditions(
            self.conditions
                .as_ref()
                .map(crate::daily::dto::RunConditionsInput::parse)
                .transpose()?,
        ))
    }
}

/// A destination of a plan (SDD §6.3): its role and, optionally, a retention of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub struct TargetInput {
    pub destination_id: String,
    pub role: TargetRoleInput,
    /// `None`: the retention of the plan.
    #[cfg_attr(feature = "ipc", serde(default))]
    pub retention: Option<RetentionInput>,
}

/// Primary or copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    feature = "ipc",
    derive(serde::Serialize, serde::Deserialize, specta::Type),
    serde(rename_all = "camelCase")
)]
pub enum TargetRoleInput {
    Primary,
    Copy,
}

/// Parses the destinations of a plan (exactly one primary, no repetitions).
pub fn parse_targets(
    targets: &[TargetInput],
    default_min_keep: NonZeroU32,
) -> Result<PlanTargets, AppError> {
    let parsed = targets
        .iter()
        .map(|t| {
            let role = match t.role {
                TargetRoleInput::Primary => TargetRole::Primary,
                TargetRoleInput::Copy => TargetRole::Copy,
            };
            let retention = t
                .retention
                .as_ref()
                .map(|r| r.parse(default_min_keep))
                .transpose()?;
            Ok(PlanTarget::new(t.destination_id.parse()?, role, retention))
        })
        .collect::<Result<Vec<_>, AppError>>()?;
    Ok(PlanTargets::new(parsed)?)
}

impl From<&PlanTarget> for TargetInput {
    fn from(t: &PlanTarget) -> Self {
        Self {
            destination_id: t.destination().to_string(),
            role: if t.is_primary() {
                TargetRoleInput::Primary
            } else {
                TargetRoleInput::Copy
            },
            retention: t.own_retention().map(RetentionInput::from),
        }
    }
}

// --- Domain → input (the edit form starts from the stored definition) ----------------------

impl From<&Source> for SourceInput {
    fn from(source: &Source) -> Self {
        let names = |items: &[TableName]| items.iter().map(ToString::to_string).collect();
        let patterns = |items: &[Glob]| items.iter().map(|g| g.as_str().to_owned()).collect();
        match source {
            Source::Database {
                access,
                database,
                selection,
                container,
                file,
            } => Self::Database {
                file: file.as_ref().map(|f| SqliteFileInput {
                    path: f.path().as_str().to_owned(),
                    volume: f.volume().map(VolumeRefInput::from),
                }),
                container: container.as_ref().map(|c| DbContainerInput {
                    name: c.name().to_string(),
                    engine: c.engine().into(),
                    user: c.user().as_str().to_owned(),
                }),
                access: (*access).into(),
                database: database.as_str().to_owned(),
                tables: match selection.tables() {
                    TableFilter::All => None,
                    TableFilter::Only(list) => Some(names(list)),
                },
                exclude_data: names(selection.exclude_data()),
            },
            Source::Files {
                access,
                root,
                include,
                exclude,
                follow_symlinks,
                preserve_metadata,
                volume,
                selection,
                docker_volume,
            } => Self::Files {
                docker_volume: docker_volume.as_ref().map(DockerVolumeInput::from),
                access: (*access).into(),
                root: root.as_str().to_owned(),
                include: patterns(include),
                exclude: patterns(exclude),
                follow_symlinks: *follow_symlinks,
                preserve_metadata: *preserve_metadata,
                volume: volume.as_ref().map(VolumeRefInput::from),
                respect_arkaignore: selection.respect_arkaignore(),
                respect_gitignore: selection.respect_gitignore(),
            },
        }
    }
}

impl From<&Schedule> for ScheduleInput {
    fn from(schedule: &Schedule) -> Self {
        match schedule {
            Schedule::Manual => Self::Manual,
            Schedule::Cron(expr) => Self::Cron {
                expr: expr.as_str().to_owned(),
            },
            Schedule::Interval(every) => Self::Interval {
                every_secs: every.get().as_secs(),
            },
            Schedule::WhenConnected { min_interval } => Self::WhenConnected {
                min_interval_secs: Some(min_interval.get().as_secs()),
            },
        }
    }
}

impl From<MisfirePolicy> for MisfireInput {
    fn from(m: MisfirePolicy) -> Self {
        match m {
            MisfirePolicy::RunOnce => Self::RunOnce,
            MisfirePolicy::Skip => Self::Skip,
        }
    }
}

impl From<&RetentionPolicy> for RetentionInput {
    fn from(r: &RetentionPolicy) -> Self {
        Self {
            keep_last: r.keep_last().map(NonZeroU32::get),
            keep_within_days: r.keep_within_days().map(NonZeroU32::get),
            gfs: r.gfs().map(|g| GfsInput {
                daily: g.daily(),
                weekly: g.weekly(),
                monthly: g.monthly(),
                yearly: g.yearly(),
            }),
            max_total_bytes: r.max_total_size().map(ByteSize::bytes),
            min_keep: Some(r.min_keep().get()),
        }
    }
}

impl From<&BackupOptions> for OptionsInput {
    fn from(o: &BackupOptions) -> Self {
        Self {
            compression: Some(match o.compression() {
                CompressionMethod::Deflate => CompressionInput::Deflate,
                CompressionMethod::Zstd => CompressionInput::Zstd,
            }),
            level: Some(o.level().get()),
            connect_timeout_secs: Some(o.connect_timeout().as_secs()),
            run_timeout_secs: o.run_timeout().map(|d| d.as_secs()),
            max_retries: Some(o.max_retries()),
            hooks: (!o.hooks().is_empty()).then(|| o.hooks().into()),
            conditions: o.conditions().map(Into::into),
            format: Some(match o.format() {
                arka_domain::shared::VersionFormat::Zip => VersionFormatInput::Zip,
                arka_domain::shared::VersionFormat::Dedup => VersionFormatInput::Dedup,
            }),
            full_read_every_days: o
                .full_read_every()
                .map(arka_domain::tasks::FullReadInterval::days),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysql_access_needs_a_password_when_new() {
        let input = AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: None,
            tls: None,
            tunnel: None,
        };
        assert!(input.check().is_ok());
        assert!(input.build(ServerId::new(), None).is_err());
        let input = AccessInput::Mysql {
            login_from: None,
            port: Some(3307),
            user: "backup".into(),
            password: Some("s3cret".into()),
            tls: Some(TlsModeInput::Required),
            tunnel: None,
        };
        let id = ServerId::new();
        let draft = input.build(id, None).unwrap();
        assert_eq!(draft.secrets.len(), 1);
        assert_eq!(
            draft.secrets[0].0.as_str(),
            format!("arka/{id}/mysql/password")
        );
        // Editing without a password keeps the reference and stores nothing.
        let edit = AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "other".into(),
            password: None,
            tls: None,
            tunnel: None,
        };
        let again = edit.build(id, Some(&draft.access)).unwrap();
        assert!(again.secrets.is_empty());
        assert!(
            matches!(again.access, Access::MySql { ref secret, .. } if secret == &draft.secrets[0].0)
        );
    }

    fn tunnel(host: &str, password: Option<&str>) -> SshTunnelInput {
        SshTunnelInput {
            host: Some(host.into()),
            user: Some("jump".into()),
            auth: Some(SshAuthInput::Password {
                password: password.map(SecretString::from),
            }),
            ..SshTunnelInput::default()
        }
    }

    #[test]
    fn a_tunnel_through_the_server_itself_with_the_sftp_login_needs_no_ssh_fields() {
        let id = ServerId::new();
        let input = AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: Some("pw".into()),
            tls: None,
            tunnel: Some(SshTunnelInput {
                same_server: true,
                use_sftp_credentials: true,
                ..SshTunnelInput::default()
            }),
        };
        input.check().unwrap();
        let draft = input.build(id, None).unwrap();
        assert_eq!(draft.secrets.len(), 1, "only the database password");
        let t = draft.access.tunnel().unwrap();
        assert_eq!(*t.via(), TunnelHost::SameServer);
        assert!(t.uses_sftp_credentials());
        assert_eq!(t.db_host(), None, "127.0.0.1 by default");
        // Its own login on the server itself: user and auth are required.
        let own = |user: Option<&str>| AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: Some("pw".into()),
            tls: None,
            tunnel: Some(SshTunnelInput {
                same_server: true,
                user: user.map(Into::into),
                auth: Some(SshAuthInput::PrivateKey {
                    key_path: "~/.ssh/id_ed25519".into(),
                    passphrase: None,
                }),
                db_host: Some("db.local".into()),
                ..SshTunnelInput::default()
            }),
        };
        assert!(own(None).check().is_err());
        let built = own(Some("deploy")).build(id, None).unwrap();
        assert_eq!(
            built
                .access
                .tunnel()
                .unwrap()
                .db_host()
                .map(ToString::to_string)
                .as_deref(),
            Some("db.local")
        );
        // A bastion can not borrow the SFTP login, and needs its host.
        let bastion = |host: Option<&str>| SshTunnelInput {
            host: host.map(Into::into),
            use_sftp_credentials: true,
            ..SshTunnelInput::default()
        };
        assert!(bastion(Some("jump")).check().is_err());
        assert!(bastion(None).check().is_err());
    }

    #[test]
    fn postgres_through_a_tunnel_keeps_its_host_key_while_the_bastion_is_the_same() {
        let id = ServerId::new();
        let input = AccessInput::Postgres {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: Some("pw".into()),
            tls: Some(TlsModeInput::Disabled),
            tunnel: Some(tunnel("bastion.example.com", Some("jump-pw"))),
        };
        input.check().unwrap();
        let draft = input.build(id, None).unwrap();
        assert_eq!(draft.secrets.len(), 2, "database and tunnel passwords");
        let Access::Postgres {
            port,
            tunnel: Some(t),
            ..
        } = &draft.access
        else {
            panic!("a tunnelled postgres access");
        };
        assert_eq!(port.get(), 5432);
        let e = t.endpoint().unwrap();
        assert_eq!(e.port, Port::SSH);
        assert!(
            matches!(e.auth, SshAuth::Password(r) if r.as_str().ends_with("/postgres/tunnel-password"))
        );
        // Trust the bastion, then edit without secrets: the key and the references stay.
        let trusted = Access::Postgres {
            port: *port,
            user: Username::new("backup").unwrap(),
            secret: draft.secrets[0].0.clone(),
            tls: TlsMode::Disabled,
            tunnel: Some(t.with_host_key(Some(
                HostKeyFingerprint::new(crate::testing::FINGERPRINT).unwrap(),
            ))),
            certificate: None,
        };
        let edit = |host: &str| AccessInput::Postgres {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: None,
            tls: None,
            tunnel: Some(tunnel(host, None)),
        };
        let again = edit("bastion.example.com")
            .build(id, Some(&trusted))
            .unwrap();
        assert!(again.secrets.is_empty());
        assert!(again.access.tunnel().unwrap().own_host_key().is_some());
        let moved = edit("other.example.com").build(id, Some(&trusted)).unwrap();
        assert!(
            moved.access.tunnel().unwrap().own_host_key().is_none(),
            "a new bastion is unknown"
        );
        // Without a tunnel any more.
        let direct = AccessInput::Postgres {
            login_from: None,
            port: None,
            user: "backup".into(),
            password: None,
            tls: None,
            tunnel: None,
        };
        assert!(
            direct
                .build(id, Some(&trusted))
                .unwrap()
                .access
                .tunnel()
                .is_none()
        );
        // A tunnel needs its password when new, and a valid bastion.
        assert!(edit("bastion.example.com").build(id, None).is_err());
        let bad = AccessInput::Mysql {
            login_from: None,
            port: None,
            user: "u".into(),
            password: None,
            tls: None,
            tunnel: Some(tunnel("not a host", None)),
        };
        assert!(bad.check().is_err());
    }

    #[test]
    fn ftp_defaults_and_its_pinned_certificate() {
        let id = ServerId::new();
        let implicit = AccessInput::Ftp {
            login_from: None,
            port: None,
            user: "web".into(),
            password: Some("pw".into()),
            security: Some(FtpSecurityInput::ImplicitTls),
        };
        let draft = implicit.build(id, None).unwrap();
        assert!(
            matches!(draft.access, Access::Ftp { port, security: FtpSecurity::ImplicitTls, .. } if port.get() == 990)
        );
        let plain = AccessInput::Ftp {
            login_from: None,
            port: None,
            user: "web".into(),
            password: Some("pw".into()),
            security: Some(FtpSecurityInput::Plain),
        };
        assert!(
            matches!(plain.build(id, None).unwrap().access, Access::Ftp { port, .. } if port.get() == 21)
        );
        let stored = Access::Ftp {
            port: Port::FTP,
            user: Username::new("web").unwrap(),
            secret: SecretRef::new("arka/x/ftp/password").unwrap(),
            security: FtpSecurity::ExplicitTls,
            certificate: Some(HostKeyFingerprint::new(crate::testing::FINGERPRINT).unwrap()),
        };
        let edit = |security| AccessInput::Ftp {
            login_from: None,
            port: None,
            user: "web".into(),
            password: None,
            security: Some(security),
        };
        let kept = edit(FtpSecurityInput::ExplicitTls)
            .build(id, Some(&stored))
            .unwrap();
        assert!(kept.secrets.is_empty());
        assert!(matches!(
            kept.access,
            Access::Ftp {
                certificate: Some(_),
                ..
            }
        ));
        let changed = edit(FtpSecurityInput::Plain)
            .build(id, Some(&stored))
            .unwrap();
        assert!(matches!(
            changed.access,
            Access::Ftp {
                certificate: None,
                ..
            }
        ));
        assert!(
            edit(FtpSecurityInput::Plain).build(id, None).is_err(),
            "a new access needs its password"
        );
    }

    #[test]
    fn sftp_keeps_trusted_host_key_when_editing() {
        let id = ServerId::new();
        let existing = Access::Sftp {
            port: Port::SSH,
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("arka/x/sftp/password").unwrap()),
            host_key: Some(
                HostKeyFingerprint::new("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s")
                    .unwrap(),
            ),
            jump: None,
        };
        // Same port: the trust is kept (a new port or host resets it).
        let input = AccessInput::Sftp {
            port: Some(22),
            user: "deploy".into(),
            auth: SshAuthInput::Password { password: None },
            jump: None,
        };
        let draft = input.build(id, Some(&existing)).unwrap();
        assert!(matches!(
            draft.access,
            Access::Sftp {
                host_key: Some(_),
                ..
            }
        ));
        let key = AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: SshAuthInput::PrivateKey {
                key_path: "relative".into(),
                passphrase: None,
            },
            jump: None,
        };
        assert!(key.check().is_err());
    }

    #[test]
    fn an_sftp_jump_round_trips_and_keeps_its_own_key() {
        let id = ServerId::new();
        let jump = |host: &str, password: Option<&str>| SftpJumpInput {
            host: Some(host.into()),
            port: Some(2222),
            user: Some("jump".into()),
            auth: Some(SshAuthInput::Password {
                password: password.map(Into::into),
            }),
        };
        let input = AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: SshAuthInput::Password {
                password: Some("pw".into()),
            },
            jump: Some(jump("bastion.example.com", Some("jump-pw"))),
        };
        assert!(input.check().is_ok());
        let draft = input.build(id, None).unwrap();
        let stored = &draft.access;
        let built = stored.sftp_jump().expect("the access jumps");
        assert_eq!(
            built.endpoint().unwrap().host.to_string(),
            "bastion.example.com"
        );
        assert!(
            draft
                .secrets
                .iter()
                .any(|(r, _)| r.as_str().ends_with("/sftp/jump-password"))
        );

        // Editing the same bastion without a secret keeps its reference and trusted key.
        let key = HostKeyFingerprint::new(crate::testing::FINGERPRINT).unwrap();
        let trusted = match stored {
            Access::Sftp {
                port,
                user,
                auth,
                host_key,
                jump: Some(j),
            } => Access::Sftp {
                port: *port,
                user: user.clone(),
                auth: auth.clone(),
                host_key: host_key.clone(),
                jump: Some(j.with_host_key(Some(key))),
            },
            _ => unreachable!(),
        };
        let again = AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: SshAuthInput::Password { password: None },
            jump: Some(jump("bastion.example.com", None)),
        }
        .build(id, Some(&trusted))
        .unwrap();
        assert!(again.secrets.is_empty());
        assert!(again.access.sftp_jump().unwrap().host_key().is_some());
        // Another bastion is unknown again.
        let moved = AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: SshAuthInput::Password { password: None },
            jump: Some(jump("other.example.com", None)),
        }
        .build(id, Some(&trusted))
        .unwrap();
        assert!(moved.access.sftp_jump().unwrap().host_key().is_none());
        // An empty bastion host is refused.
        let bad = AccessInput::Sftp {
            port: None,
            user: "deploy".into(),
            auth: SshAuthInput::Password {
                password: Some("pw".into()),
            },
            jump: Some(jump("  ", Some("pw"))),
        };
        assert!(bad.check().is_err());
    }

    #[test]
    fn retention_and_options_parse() {
        let r = RetentionInput {
            keep_last: Some(7),
            ..Default::default()
        };
        let policy = r.parse(NonZeroU32::MIN).unwrap();
        assert_eq!(policy, RetentionPolicy::basic());
        let bad = RetentionInput {
            keep_last: Some(0),
            ..Default::default()
        };
        assert!(bad.parse(NonZeroU32::MIN).is_err());
        assert_eq!(
            OptionsInput::default().parse().unwrap(),
            BackupOptions::default()
        );
        let bad = OptionsInput {
            level: Some(12),
            ..Default::default()
        };
        assert!(bad.parse().is_err());
    }

    #[test]
    fn stored_definitions_round_trip_through_the_inputs() {
        let source = SourceInput::Database {
            access: AccessKindDto::Mysql,
            database: "shop".into(),
            tables: Some(vec!["orders".into()]),
            exclude_data: vec!["orders".into()],
            container: None,
            file: None,
        };
        assert_eq!(SourceInput::from(&source.parse().unwrap()), source);
        let in_container = SourceInput::Database {
            access: AccessKindDto::Docker,
            database: "shop".into(),
            tables: None,
            exclude_data: vec![],
            container: Some(DbContainerInput {
                name: "shop-db".into(),
                engine: crate::containers::dto::ContainerDbEngineDto::Mysql,
                user: "root".into(),
            }),
            file: None,
        };
        let parsed = in_container
            .parse_on(arka_domain::shared::ServerId::new())
            .unwrap();
        assert!(
            parsed
                .container()
                .unwrap()
                .secret()
                .as_str()
                .contains("/container-db/shop-db")
        );
        assert_eq!(SourceInput::from(&parsed), in_container);
        let mut without = in_container.clone();
        if let SourceInput::Database { container, .. } = &mut without {
            *container = None;
        }
        assert!(without.parse().is_err(), "docker needs its container");
        let files = SourceInput::Files {
            access: AccessKindDto::Sftp,
            root: "/var/www".into(),
            include: vec!["**/*.php".into()],
            exclude: vec!["cache/**".into()],
            follow_symlinks: true,
            preserve_metadata: false,
            volume: None,
            respect_arkaignore: true,
            respect_gitignore: false,
            docker_volume: None,
        };
        assert_eq!(SourceInput::from(&files.parse().unwrap()), files);
        for schedule in [
            ScheduleInput::Manual,
            ScheduleInput::Cron {
                expr: "15 3 * * *".into(),
            },
            ScheduleInput::Interval { every_secs: 3600 },
        ] {
            assert_eq!(ScheduleInput::from(&schedule.parse().unwrap()), schedule);
        }
        let retention = RetentionInput {
            keep_last: Some(7),
            keep_within_days: Some(30),
            gfs: Some(GfsInput {
                daily: 7,
                weekly: 4,
                monthly: 12,
                yearly: 2,
            }),
            max_total_bytes: Some(10_000_000_000),
            min_keep: Some(2),
        };
        assert_eq!(
            RetentionInput::from(&retention.parse(NonZeroU32::MIN).unwrap()),
            retention
        );
        let options = OptionsInput::from(&BackupOptions::default());
        assert_eq!(options.parse().unwrap(), BackupOptions::default());
    }

    #[test]
    fn source_checks_access_compatibility() {
        let s = SourceInput::Database {
            access: AccessKindDto::Sftp,
            database: "shop".into(),
            tables: None,
            exclude_data: vec![],
            container: None,
            file: None,
        };
        assert!(s.parse().is_err());
        let s = SourceInput::Files {
            access: AccessKindDto::Sftp,
            root: "/var/www".into(),
            include: vec!["**/*.php".into()],
            exclude: vec![],
            follow_symlinks: false,
            preserve_metadata: true,
            volume: None,
            respect_arkaignore: true,
            respect_gitignore: false,
            docker_volume: None,
        };
        assert!(matches!(s.parse().unwrap(), Source::Files { .. }));
    }
}
