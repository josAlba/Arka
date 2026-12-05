//! JSON of the inventory value objects (`accesses_json`, snapshot access).

use arka_application::ports::RepoError;
use arka_domain::inventory::{
    Access, AccessKind, DockerTransport, Host, HostKeyFingerprint, KeyFilePath, LocalFolder,
    MonitoringMode, Port, RedisCopy, SecretRef, SftpJump, SocketPath, SshAuth, SshLogin, SshTunnel,
    TunnelHost, TunnelLogin, Username,
};
use serde::{Deserialize, Serialize};

use super::enums;
use super::tasks::VolumeRefJson;
use crate::persistence::codec::{corrupt, valid};
use arka_domain::tasks::RemotePath;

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

/// The SSH tunnel of a database access. Tunnels stored before "same server" and "SFTP
/// credentials" existed (SDD §6.2) only have `host`, `port`, `user`, `auth` and `host_key`: the
/// new fields default to a bastion with its own login and the database at the server's host.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TunnelJson {
    #[serde(default)]
    same_server: bool,
    /// The bastion (absent with `same_server`).
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    sftp_credentials: bool,
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    auth: Option<SshAuthJson>,
    #[serde(default)]
    host_key: Option<String>,
    /// The database host as seen from the SSH host (absent: the default).
    #[serde(default)]
    db_host: Option<String>,
}

impl From<&SshTunnel> for TunnelJson {
    fn from(t: &SshTunnel) -> Self {
        let (same_server, host) = match t.via() {
            TunnelHost::SameServer => (true, None),
            TunnelHost::Bastion(h) => (false, Some(h.to_string())),
        };
        let mut json = Self {
            same_server,
            host,
            sftp_credentials: false,
            port: None,
            user: None,
            auth: None,
            host_key: None,
            db_host: t.db_host().map(ToString::to_string),
        };
        match t.login() {
            TunnelLogin::SftpCredentials => json.sftp_credentials = true,
            TunnelLogin::Own(login) => {
                json.port = Some(login.port.get());
                json.user = Some(login.user.as_str().to_owned());
                json.auth = Some((&login.auth).into());
                json.host_key = login.host_key.as_ref().map(|k| k.as_str().to_owned());
            }
        }
        json
    }
}

impl TunnelJson {
    fn into_domain(self) -> Result<SshTunnel, RepoError> {
        let missing = |field: &str| corrupt(format_args!("tunnel without {field}"));
        let via = if self.same_server {
            TunnelHost::SameServer
        } else {
            TunnelHost::Bastion(valid(Host::parse(
                &self.host.ok_or_else(|| missing("host"))?,
            ))?)
        };
        let login = if self.sftp_credentials {
            TunnelLogin::SftpCredentials
        } else {
            TunnelLogin::Own(SshLogin {
                port: valid(Port::new(self.port.ok_or_else(|| missing("port"))?))?,
                user: valid(Username::new(self.user.ok_or_else(|| missing("user"))?))?,
                auth: self.auth.ok_or_else(|| missing("auth"))?.into_domain()?,
                host_key: fingerprint(self.host_key)?,
            })
        };
        let db_host = self.db_host.map(|h| valid(Host::parse(&h))).transpose()?;
        valid(SshTunnel::build(via, login, db_host))
    }
}

fn fingerprint(raw: Option<String>) -> Result<Option<HostKeyFingerprint>, RepoError> {
    raw.map(|k| valid(HostKeyFingerprint::new(k))).transpose()
}

/// The starting folder of a `Local` access.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct LocalFolderJson {
    path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    volume: Option<VolumeRefJson>,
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
        tunnel: Option<Box<TunnelJson>>,
        /// Pinned TLS certificate of the database (TOFU). Absent in rows written before it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        certificate: Option<String>,
    },
    Postgres {
        port: u16,
        user: String,
        secret: String,
        tls: String,
        tunnel: Option<Box<TunnelJson>>,
        /// Pinned TLS certificate of the database (TOFU). Absent in rows written before it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        certificate: Option<String>,
    },
    Sftp {
        port: u16,
        user: String,
        auth: SshAuthJson,
        host_key: Option<String>,
        /// The bastion it jumps through (`ProxyJump`). Absent in rows written before it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jump: Option<TunnelJson>,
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
    /// `folder` is absent in rows written before the starting folder (and without one).
    Local {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder: Option<LocalFolderJson>,
    },
    /// The Docker engine (ADR-010).
    Docker {
        transport: DockerTransportJson,
        monitoring: String,
    },
    /// MongoDB (RF-56).
    Mongo {
        port: u16,
        user: String,
        secret: String,
        tls: String,
        /// Boxed: keeps the enum (and the destinations' location) small.
        tunnel: Option<Box<TunnelJson>>,
        auth_source: String,
        /// Pinned TLS certificate of the database (TOFU). Absent in rows written before it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        certificate: Option<String>,
    },
    /// Redis (RF-57).
    Redis {
        port: u16,
        user: Option<String>,
        secret: Option<String>,
        copy: RedisCopyJson,
    },
}

/// How the RDB of Redis is copied.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "snake_case")]
pub(crate) enum RedisCopyJson {
    Network,
    Sftp,
    Ssh {
        port: u16,
        user: String,
        auth: SshAuthJson,
        host_key: Option<String>,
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
                certificate,
            } => Self::Mysql {
                port: port.get(),
                user: user.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
                tls: tls.as_str().to_owned(),
                tunnel: tunnel.as_ref().map(|t| Box::new(t.into())),
                certificate: certificate.as_ref().map(|k| k.as_str().to_owned()),
            },
            Access::Postgres {
                port,
                user,
                secret,
                tls,
                tunnel,
                certificate,
            } => Self::Postgres {
                port: port.get(),
                user: user.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
                tls: tls.as_str().to_owned(),
                tunnel: tunnel.as_ref().map(|t| Box::new(t.into())),
                certificate: certificate.as_ref().map(|k| k.as_str().to_owned()),
            },
            Access::Sftp {
                port,
                user,
                auth,
                host_key,
                jump,
            } => Self::Sftp {
                port: port.get(),
                user: user.as_str().to_owned(),
                auth: auth.into(),
                host_key: host_key.as_ref().map(|k| k.as_str().to_owned()),
                jump: jump.as_ref().map(|j| TunnelJson::from(j.tunnel())),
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
            Access::Local { folder } => Self::Local {
                folder: folder.as_ref().map(|f| LocalFolderJson {
                    path: f.path().as_str().to_owned(),
                    volume: f.volume().map(VolumeRefJson::from),
                }),
            },
            Access::Docker {
                transport,
                monitoring,
            } => Self::Docker {
                transport: transport.into(),
                monitoring: monitoring.as_str().to_owned(),
            },
            Access::Mongo {
                port,
                user,
                secret,
                tls,
                tunnel,
                auth_source,
                certificate,
            } => Self::Mongo {
                port: port.get(),
                user: user.as_str().to_owned(),
                secret: secret.as_str().to_owned(),
                tls: tls.as_str().to_owned(),
                tunnel: tunnel.as_ref().map(|t| Box::new(t.into())),
                auth_source: auth_source.as_str().to_owned(),
                certificate: certificate.as_ref().map(|k| k.as_str().to_owned()),
            },
            Access::Redis {
                port,
                user,
                secret,
                copy,
            } => Self::Redis {
                port: port.get(),
                user: user.as_ref().map(|u| u.as_str().to_owned()),
                secret: secret.as_ref().map(|r| r.as_str().to_owned()),
                copy: match copy {
                    RedisCopy::Network => RedisCopyJson::Network,
                    RedisCopy::SftpCredentials => RedisCopyJson::Sftp,
                    RedisCopy::Ssh {
                        port,
                        user,
                        auth,
                        host_key,
                    } => RedisCopyJson::Ssh {
                        port: port.get(),
                        user: user.as_str().to_owned(),
                        auth: auth.into(),
                        host_key: host_key.as_ref().map(|k| k.as_str().to_owned()),
                    },
                },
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
            Self::Local { .. } => AccessKind::Local,
            Self::Docker { .. } => AccessKind::Docker,
            Self::Mongo { .. } => AccessKind::Mongo,
            Self::Redis { .. } => AccessKind::Redis,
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
                certificate,
            } => Access::MySql {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                secret: valid(SecretRef::new(secret))?,
                tls: enums::tls_mode(&tls)?,
                tunnel: tunnel.map(|t| t.into_domain()).transpose()?,
                certificate: fingerprint(certificate)?,
            },
            Self::Postgres {
                port,
                user,
                secret,
                tls,
                tunnel,
                certificate,
            } => Access::Postgres {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                secret: valid(SecretRef::new(secret))?,
                tls: enums::tls_mode(&tls)?,
                tunnel: tunnel.map(|t| t.into_domain()).transpose()?,
                certificate: fingerprint(certificate)?,
            },
            Self::Sftp {
                port,
                user,
                auth,
                host_key,
                jump,
            } => Access::Sftp {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                auth: auth.into_domain()?,
                host_key: fingerprint(host_key)?,
                jump: jump
                    .map(|j| valid(SftpJump::from_tunnel(j.into_domain()?)))
                    .transpose()?,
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
            Self::Local { folder } => Access::Local {
                folder: folder
                    .map(|f| -> Result<LocalFolder, RepoError> {
                        Ok(LocalFolder::new(
                            valid(RemotePath::new(f.path))?,
                            f.volume.map(VolumeRefJson::into_domain).transpose()?,
                        ))
                    })
                    .transpose()?,
            },
            Self::Docker {
                transport,
                monitoring,
            } => Access::Docker {
                transport: transport.into_domain()?,
                monitoring: valid(MonitoringMode::parse(&monitoring))?,
            },
            Self::Mongo {
                port,
                user,
                secret,
                tls,
                tunnel,
                auth_source,
                certificate,
            } => Access::Mongo {
                port: valid(Port::new(port))?,
                user: valid(Username::new(user))?,
                secret: valid(SecretRef::new(secret))?,
                tls: enums::tls_mode(&tls)?,
                tunnel: tunnel.map(|t| (*t).into_domain()).transpose()?,
                auth_source: valid(arka_domain::tasks::DbName::new(auth_source))?,
                certificate: fingerprint(certificate)?,
            },
            Self::Redis {
                port,
                user,
                secret,
                copy,
            } => Access::Redis {
                port: valid(Port::new(port))?,
                user: user.map(|u| valid(Username::new(u))).transpose()?,
                secret: secret.map(|r| valid(SecretRef::new(r))).transpose()?,
                copy: match copy {
                    RedisCopyJson::Network => RedisCopy::Network,
                    RedisCopyJson::Sftp => RedisCopy::SftpCredentials,
                    RedisCopyJson::Ssh {
                        port,
                        user,
                        auth,
                        host_key,
                    } => RedisCopy::Ssh {
                        port: valid(Port::new(port))?,
                        user: valid(Username::new(user))?,
                        auth: auth.into_domain()?,
                        host_key: fingerprint(host_key)?,
                    },
                },
            },
        })
    }
}

#[cfg(test)]
mod tunnel_compat_tests {
    use super::*;

    #[test]
    fn a_tunnel_stored_before_same_server_is_still_a_bastion() {
        let old = r#"{"host":"bastion.example.com","port":2222,"user":"jump",
                      "auth":{"method":"password","secret":"arka/x/mysql/tunnel-password"},
                      "host_key":null}"#;
        let t = serde_json::from_str::<TunnelJson>(old)
            .unwrap()
            .into_domain()
            .unwrap();
        let e = t.endpoint().unwrap();
        assert_eq!(e.host.to_string(), "bastion.example.com");
        assert_eq!(e.port.get(), 2222);
        assert_eq!(e.db_host, None, "the server's host, as before");
    }

    #[test]
    fn the_new_choices_round_trip() {
        let t = SshTunnel::build(
            TunnelHost::SameServer,
            TunnelLogin::SftpCredentials,
            Some(Host::parse("10.0.0.5").unwrap()),
        )
        .unwrap();
        let json = serde_json::to_string(&TunnelJson::from(&t)).unwrap();
        let back = serde_json::from_str::<TunnelJson>(&json)
            .unwrap()
            .into_domain()
            .unwrap();
        assert_eq!(back, t);
    }
}

#[cfg(test)]
mod tests {
    use arka_domain::storage::{RelativePath, VolumeUuid};
    use arka_domain::tasks::VolumeRef;

    use super::*;

    #[test]
    fn a_local_access_without_a_folder_still_loads() {
        let json: AccessJson = serde_json::from_str(r#"{"kind":"local"}"#).unwrap();
        assert_eq!(json.into_domain().unwrap(), Access::local());
        let written = serde_json::to_string(&AccessJson::from(&Access::local())).unwrap();
        assert_eq!(written, r#"{"kind":"local"}"#);
    }

    #[test]
    fn the_local_folder_and_its_volume_round_trip() {
        let volume = VolumeRef::new(
            VolumeUuid::new("6F1C2A3B-1111-2222-3333-444455556666").unwrap(),
            RelativePath::new("Fotos").unwrap(),
            "FOTOS",
        )
        .unwrap();
        let access = Access::Local {
            folder: Some(LocalFolder::new(
                RemotePath::new("/Volumes/FOTOS/Fotos").unwrap(),
                Some(volume),
            )),
        };
        let json = serde_json::to_string(&AccessJson::from(&access)).unwrap();
        let back: AccessJson = serde_json::from_str(&json).unwrap();
        assert_eq!(back.into_domain().unwrap(), access);
    }

    #[test]
    fn an_sftp_jump_round_trips_without_breaking_old_rows() {
        let access = Access::Sftp {
            port: Port::SSH,
            user: Username::new("deploy").unwrap(),
            auth: SshAuth::Password(SecretRef::new("k/sftp").unwrap()),
            host_key: None,
            jump: Some(SftpJump::new(
                Host::parse("bastion.example.com").unwrap(),
                Port::new(2222).unwrap(),
                Username::new("jump").unwrap(),
                SshAuth::Password(SecretRef::new("k/jump").unwrap()),
                Some(
                    HostKeyFingerprint::new("SHA256:uNiVztksCsDhcc0u9e8BujQXVUpKZIDTMczCvj3tD2s")
                        .unwrap(),
                ),
            )),
        };
        let json = serde_json::to_string(&AccessJson::from(&access)).unwrap();
        let back: AccessJson = serde_json::from_str(&json).unwrap();
        assert_eq!(back.into_domain().unwrap(), access);
        // A row from before the jump loads as a direct access.
        let old: AccessJson = serde_json::from_str(
            r#"{"kind":"sftp","port":22,"user":"deploy","auth":{"method":"password","secret":"k/sftp"},"host_key":null}"#,
        )
        .unwrap();
        assert!(matches!(
            old.into_domain().unwrap(),
            Access::Sftp { jump: None, .. }
        ));
    }
}
