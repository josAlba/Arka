//! JSON of the inventory value objects (`accesses_json`, snapshot access).

use arka_application::ports::RepoError;
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, Host, HostKeyFingerprint, KeyFilePath, MonitoringMode,
    Port, SecretRef, SocketPath, SshAuth, SshTunnel, Username,
};
use serde::{Deserialize, Serialize};

use super::enums;
use crate::persistence::codec::valid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub(crate) enum SshAuthJson {
    Password {
        secret: String,
    },
    PrivateKey {
        path: String,
        passphrase: Option<String>,
    },
}

impl From<&SshAuth> for SshAuthJson {
    fn from(auth: &SshAuth) -> Self {
        match auth {
            SshAuth::Password(secret) => Self::Password {
                secret: secret.as_str().to_owned(),
            },
            SshAuth::PrivateKey { path, passphrase } => Self::PrivateKey {
                path: path.as_str().to_owned(),
                passphrase: passphrase.as_ref().map(|p| p.as_str().to_owned()),
            },
        }
    }
}

impl SshAuthJson {
    fn into_domain(self) -> Result<SshAuth, RepoError> {
        Ok(match self {
            Self::Password { secret } => SshAuth::Password(valid(SecretRef::new(secret))?),
            Self::PrivateKey { path, passphrase } => SshAuth::PrivateKey {
                path: valid(KeyFilePath::new(path))?,
                passphrase: passphrase.map(|p| valid(SecretRef::new(p))).transpose()?,
            },
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TunnelJson {
    host: String,
    port: u16,
    user: String,
    auth: SshAuthJson,
    host_key: Option<String>,
}

impl From<&SshTunnel> for TunnelJson {
    fn from(t: &SshTunnel) -> Self {
        Self {
            host: t.host().to_string(),
            port: t.port().get(),
            user: t.user().as_str().to_owned(),
            auth: t.auth().into(),
            host_key: t.host_key().map(|k| k.as_str().to_owned()),
        }
    }
}

impl TunnelJson {
    fn into_domain(self) -> Result<SshTunnel, RepoError> {
        Ok(SshTunnel::new(
            valid(Host::parse(&self.host))?,
            valid(Port::new(self.port))?,
            valid(Username::new(self.user))?,
            self.auth.into_domain()?,
            fingerprint(self.host_key)?,
        ))
    }
}

fn fingerprint(raw: Option<String>) -> Result<Option<HostKeyFingerprint>, RepoError> {
    raw.map(|k| valid(HostKeyFingerprint::new(k))).transpose()
}

/// One access of a server. Only references to secrets are stored, never secrets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum AccessJson {
    Mysql {
        port: u16,
        user: String,
        secret: String,
        tls: String,
        tunnel: Option<TunnelJson>,
    },
    Postgres {
        port: u16,
        user: String,
        secret: String,
        tls: String,
        tunnel: Option<TunnelJson>,
    },
    Sftp {
        port: u16,
        user: String,
        auth: SshAuthJson,
        host_key: Option<String>,
    },
    Ftp {
        port: u16,
        user: String,
        secret: String,
        security: String,
        /// Pinned TLS certificate (FTPS, TOFU). Absent in rows written before certificate pinning.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        certificate: Option<String>,
    },
    Local,
    /// The Docker engine (ADR-010).
    Docker {
        transport: DockerTransportJson,
        monitoring: String,
    },
}

/// How the Docker access travels.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "snake_case")]
pub(crate) enum DockerTransportJson {
    Ssh {
        port: u16,
        user: String,
        auth: SshAuthJson,
        host_key: Option<String>,
        socket: String,
    },
    Sftp {
        socket: String,
    },
    Local {
        socket: String,
    },
}

impl From<&DockerTransport> for DockerTransportJson {
    fn from(t: &DockerTransport) -> Self {
        match t {
            DockerTransport::Ssh {
                port,
                user,
                auth,
                host_key,
                socket,
            } => Self::Ssh {
                port: port.get(),
                user: user.as_str().to_owned(),
                auth: auth.into(),
                host_key: host_key.as_ref().map(|k| k.as_str().to_owned()),
                socket: socket.as_str().to_owned(),
            },
            DockerTransport::SftpCredentials { socket } => Self::Sftp {
                socket: socket.as_str().to_owned(),
            },
            DockerTransport::Local { socket } => Self::Local {
                socket: socket.as_str().to_owned(),
            },
        }
    }
}

impl DockerTransportJson {
    fn into_domain(self) -> Result<DockerTransport, RepoError> {
        Ok(match self {
            Self::Ssh {
                port,
                user,
                auth,
                host_key,
                socket,
            } => DockerTransport::Ssh {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                auth: auth.into_domain()?,
                host_key: fingerprint(host_key)?,
                socket: valid(SocketPath::new(socket))?,
            },
            Self::Sftp { socket } => DockerTransport::SftpCredentials {
                socket: valid(SocketPath::new(socket))?,
            },
            Self::Local { socket } => DockerTransport::Local {
                socket: valid(SocketPath::new(socket))?,
            },
        })
    }
}

impl From<&Access> for AccessJson {
    fn from(access: &Access) -> Self {
        match access {
            Access::MySql {
                port,
                user,
                secret,
                tls,
                tunnel,
            } => Self::Mysql {
                port: port.get(),
                user: user.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
                tls: tls.as_str().to_owned(),
                tunnel: tunnel.as_ref().map(Into::into),
            },
            Access::Postgres {
                port,
                user,
                secret,
                tls,
                tunnel,
            } => Self::Postgres {
                port: port.get(),
                user: user.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
                tls: tls.as_str().to_owned(),
                tunnel: tunnel.as_ref().map(Into::into),
            },
            Access::Sftp {
                port,
                user,
                auth,
                host_key,
            } => Self::Sftp {
                port: port.get(),
                user: user.as_str().to_owned(),
                auth: auth.into(),
                host_key: host_key.as_ref().map(|k| k.as_str().to_owned()),
            },
            Access::Ftp {
                port,
                user,
                secret,
                security,
                certificate,
            } => Self::Ftp {
                port: port.get(),
                user: user.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
                security: security.as_str().to_owned(),
                certificate: certificate.as_ref().map(|k| k.as_str().to_owned()),
            },
            Access::Local => Self::Local,
            Access::Docker {
                transport,
                monitoring,
            } => Self::Docker {
                transport: transport.into(),
                monitoring: monitoring.as_str().to_owned(),
            },
        }
    }
}

impl AccessJson {
    pub(crate) const fn kind(&self) -> AccessKind {
        match self {
            Self::Mysql { .. } => AccessKind::MySql,
            Self::Postgres { .. } => AccessKind::Postgres,
            Self::Sftp { .. } => AccessKind::Sftp,
            Self::Ftp { .. } => AccessKind::Ftp,
            Self::Local => AccessKind::Local,
            Self::Docker { .. } => AccessKind::Docker,
        }
    }

    pub(crate) fn into_domain(self) -> Result<Access, RepoError> {
        Ok(match self {
            Self::Mysql {
                port,
                user,
                secret,
                tls,
                tunnel,
            } => Access::MySql {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                secret: valid(SecretRef::new(secret))?,
                tls: enums::tls_mode(&tls)?,
                tunnel: tunnel.map(TunnelJson::into_domain).transpose()?,
            },
            Self::Postgres {
                port,
                user,
                secret,
                tls,
                tunnel,
            } => Access::Postgres {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                secret: valid(SecretRef::new(secret))?,
                tls: enums::tls_mode(&tls)?,
                tunnel: tunnel.map(TunnelJson::into_domain).transpose()?,
            },
            Self::Sftp {
                port,
                user,
                auth,
                host_key,
            } => Access::Sftp {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                auth: auth.into_domain()?,
                host_key: fingerprint(host_key)?,
            },
            Self::Ftp {
                port,
                user,
                secret,
                security,
                certificate,
            } => Access::Ftp {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                secret: valid(SecretRef::new(secret))?,
                security: enums::ftp_security(&security)?,
                certificate: fingerprint(certificate)?,
            },
            Self::Local => Access::Local,
            Self::Docker {
                transport,
                monitoring,
            } => Access::Docker {
                transport: transport.into_domain()?,
                monitoring: valid(MonitoringMode::parse(&monitoring))?,
            },
        })
    }
}
