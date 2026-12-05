//! The ways to reach a server.

use std::fmt;

use super::{
    DockerTransport, FtpSecurity, HostKeyFingerprint, LocalFolder, MonitoringMode, Port, SecretRef,
    SftpJump, SshAuth, SshTunnel, TlsMode,
};
use crate::shared::DomainError;
use crate::shared::text::text_newtype;
use crate::tasks::DbName;

text_newtype!(
    /// User name for a protocol login.
    Username,
    "username",
    128
);

/// A protocol to enter a server, with its validated configuration (no protocol logic).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Access {
    MySql {
        port: Port,
        user: Username,
        secret: SecretRef,
        tls: TlsMode,
        tunnel: Option<SshTunnel>,
        /// SHA-256 of the TLS certificate of the database, trusted on first use (TOFU, SDD
        /// §16) when it is not valid for a public CA. Only without a tunnel (through one, the
        /// SSH host key of the tunnel protects the way). Same `SHA256:…` format as a host key.
        certificate: Option<HostKeyFingerprint>,
    },
    Postgres {
        port: Port,
        user: Username,
        secret: SecretRef,
        tls: TlsMode,
        tunnel: Option<SshTunnel>,
        /// SHA-256 of the TLS certificate of the database, trusted on first use (TOFU, SDD
        /// §16) when it is not valid for a public CA. Only without a tunnel (through one, the
        /// SSH host key of the tunnel protects the way). Same `SHA256:…` format as a host key.
        certificate: Option<HostKeyFingerprint>,
    },
    Sftp {
        port: Port,
        user: Username,
        auth: SshAuth,
        host_key: Option<HostKeyFingerprint>,
        /// The bastion it jumps through (`ProxyJump`, SDD §6.2), with its own TOFU key.
        /// `None`: the target is reached directly.
        jump: Option<SftpJump>,
    },
    Ftp {
        port: Port,
        user: Username,
        secret: SecretRef,
        security: FtpSecurity,
        /// SHA-256 of a TLS certificate trusted on first use (FTPS whose certificate is not
        /// valid for a public CA). Same `SHA256:…` format as an SSH host key.
        certificate: Option<HostKeyFingerprint>,
    },
    /// Files or databases of this same Mac, optionally starting at a folder.
    Local { folder: Option<LocalFolder> },
    /// The Docker engine of the server, read-only (ADR-010). Not a backup resource.
    Docker {
        transport: DockerTransport,
        monitoring: MonitoringMode,
    },
    /// MongoDB (RF-56): dumped with `mongodump --archive --gzip`, directly (optional TLS) or
    /// through an SSH tunnel like MySQL and PostgreSQL. `Preferred` TLS is not offered: the
    /// tools only know "TLS" or "no TLS".
    Mongo {
        port: Port,
        user: Username,
        secret: SecretRef,
        tls: TlsMode,
        tunnel: Option<SshTunnel>,
        /// The database the user is defined in (`--authenticationDatabase`, `admin`).
        auth_source: DbName,
        /// SHA-256 of the TLS certificate of the database, trusted on first use (TOFU, SDD
        /// §16) when it is not valid for a public CA. Only without a tunnel (through one, the
        /// SSH host key of the tunnel protects the way). Same `SHA256:…` format as a host key.
        certificate: Option<HostKeyFingerprint>,
    },
    /// Redis (RF-57) with `requirepass` (no user) or an ACL user. The RDB comes through SSH
    /// (`BGSAVE` + copy of `dump.rdb`) or over the network (`redis-cli --rdb`).
    Redis {
        port: Port,
        /// The ACL user (`None`: the `default` user, `requirepass`).
        user: Option<Username>,
        /// `None`: Redis without a password.
        secret: Option<SecretRef>,
        copy: RedisCopy,
    },
}

/// How the RDB of a Redis access reaches this Mac.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum RedisCopy {
    /// `redis-cli --rdb` over the network (the replication protocol): no SSH needed.
    Network,
    /// With the login, secrets and trusted host key of the server's SFTP access: `BGSAVE`
    /// through an SSH tunnel to `127.0.0.1:<port>` and the copy of `dump.rdb` by SFTP. The SFTP
    /// access cannot be removed while this uses it.
    SftpCredentials,
    /// The same, with the SFTP login already resolved (`Server::effective_access`).
    Ssh {
        port: Port,
        user: Username,
        auth: SshAuth,
        host_key: Option<HostKeyFingerprint>,
    },
}

impl RedisCopy {
    #[must_use]
    pub const fn is_ssh(&self) -> bool {
        !matches!(self, Self::Network)
    }
}

impl Access {
    /// The `Local` access without a starting folder.
    #[must_use]
    pub const fn local() -> Self {
        Self::Local { folder: None }
    }

    /// The starting folder of a `Local` access.
    #[must_use]
    pub const fn local_folder(&self) -> Option<&LocalFolder> {
        match self {
            Self::Local { folder } => folder.as_ref(),
            _ => None,
        }
    }

    /// The user and the password (its keychain reference) of the access, if it logs in with
    /// both: databases, FTP, SFTP with a password and Redis with an ACL user and a password.
    #[must_use]
    pub const fn password_login(&self) -> Option<(&Username, &SecretRef)> {
        match self {
            Self::MySql { user, secret, .. }
            | Self::Postgres { user, secret, .. }
            | Self::Mongo { user, secret, .. }
            | Self::Ftp { user, secret, .. }
            | Self::Sftp {
                user,
                auth: SshAuth::Password(secret),
                ..
            }
            | Self::Redis {
                user: Some(user),
                secret: Some(secret),
                ..
            } => Some((user, secret)),
            _ => None,
        }
    }

    /// The same access logging in with the user and password of `lender` (SDD §6.2, "usar el
    /// usuario y la contraseña de SFTP"): it keeps a reference to the same keychain item, so
    /// changing the password of the lender changes it for both.
    pub fn sharing_login_of(&self, lender: &Self) -> Result<Self, DomainError> {
        let refused = || DomainError::LoginNotShareable {
            access: self.kind().as_str(),
            from: lender.kind().as_str(),
        };
        if !self.kind().can_borrow_login()
            || !lender.kind().can_lend_login()
            || lender.kind() == self.kind()
        {
            return Err(refused());
        }
        let (user, secret) = lender.password_login().ok_or_else(refused)?;
        let (user, secret) = (user.clone(), secret.clone());
        let mut access = self.clone();
        match &mut access {
            Self::MySql {
                user: u, secret: s, ..
            }
            | Self::Postgres {
                user: u, secret: s, ..
            }
            | Self::Mongo {
                user: u, secret: s, ..
            }
            | Self::Ftp {
                user: u, secret: s, ..
            } => {
                *u = user;
                *s = secret;
            }
            Self::Redis {
                user: u, secret: s, ..
            } => {
                *u = Some(user);
                *s = Some(secret);
            }
            _ => return Err(refused()),
        }
        Ok(access)
    }

    /// Reaches only this computer: `Local` and the Docker of this Mac. A server whose accesses
    /// are all like this does not need a host (it is `localhost`).
    #[must_use]
    pub const fn is_on_this_machine(&self) -> bool {
        matches!(
            self,
            Self::Local { .. }
                | Self::Docker {
                    transport: DockerTransport::Local { .. },
                    ..
                }
        )
    }

    #[must_use]
    pub const fn kind(&self) -> AccessKind {
        match self {
            Self::MySql { .. } => AccessKind::MySql,
            Self::Postgres { .. } => AccessKind::Postgres,
            Self::Sftp { .. } => AccessKind::Sftp,
            Self::Ftp { .. } => AccessKind::Ftp,
            Self::Local { .. } => AccessKind::Local,
            Self::Docker { .. } => AccessKind::Docker,
            Self::Mongo { .. } => AccessKind::Mongo,
            Self::Redis { .. } => AccessKind::Redis,
        }
    }

    /// How the data of this access travels to this Mac (SDD §14.3, "candado de tránsito").
    /// `None` for this same Mac (nothing crosses the network).
    #[must_use]
    pub const fn transit(&self) -> Option<TransitChannel> {
        match self {
            Self::MySql { tls, tunnel, .. }
            | Self::Postgres { tls, tunnel, .. }
            | Self::Mongo { tls, tunnel, .. } => Some(if tunnel.is_some() {
                TransitChannel::SshTunnel
            } else {
                match tls {
                    TlsMode::Disabled => TransitChannel::PlainDatabase,
                    TlsMode::Preferred => TransitChannel::TlsIfOffered,
                    TlsMode::Required | TlsMode::VerifyIdentity => TransitChannel::Tls,
                }
            }),
            Self::Sftp { .. } => Some(TransitChannel::Ssh),
            Self::Ftp { security, .. } => Some(match security {
                FtpSecurity::Plain => TransitChannel::PlainFtp,
                FtpSecurity::ExplicitTls | FtpSecurity::ImplicitTls => TransitChannel::Ftps,
            }),
            Self::Docker {
                transport: DockerTransport::Local { .. },
                ..
            } => None,
            Self::Docker { .. } => Some(TransitChannel::Ssh),
            Self::Local { .. } => None,
            Self::Redis { copy, .. } => Some(if copy.is_ssh() {
                TransitChannel::Ssh
            } else {
                TransitChannel::PlainDatabase
            }),
        }
    }

    /// How safe that channel is (the three states of the transit lock, SDD §14.3):
    /// - **verified**: encrypted to a server whose identity was checked: an SSH host key
    ///   (confirmed before any copy), FTPS (a public CA or a pinned certificate), a database
    ///   with `VerifyIdentity` or with a pinned certificate (`Preferred` then never falls back
    ///   to clear text);
    /// - **unverified**: encrypted, but nobody checked whose the certificate is (`Required`
    ///   without a pinned certificate);
    /// - **open**: in clear, or it may be (`Disabled`, plain FTP, Redis over the network, and
    ///   `Preferred` without a pinned certificate: the server may not offer TLS).
    ///
    /// `None` for this same Mac.
    #[must_use]
    pub const fn transit_security(&self) -> Option<TransitSecurity> {
        match self {
            Self::MySql {
                tls,
                tunnel,
                certificate,
                ..
            }
            | Self::Postgres {
                tls,
                tunnel,
                certificate,
                ..
            }
            | Self::Mongo {
                tls,
                tunnel,
                certificate,
                ..
            } => Some(if tunnel.is_some() {
                TransitSecurity::Verified
            } else {
                match (tls, certificate.is_some()) {
                    (TlsMode::Disabled, _) => TransitSecurity::Open,
                    (TlsMode::VerifyIdentity, _)
                    | (TlsMode::Preferred | TlsMode::Required, true) => TransitSecurity::Verified,
                    (TlsMode::Required, false) => TransitSecurity::Unverified,
                    (TlsMode::Preferred, false) => TransitSecurity::Open,
                }
            }),
            _ => match self.transit() {
                Some(channel) if channel.is_encrypted() => Some(TransitSecurity::Verified),
                Some(_) => Some(TransitSecurity::Open),
                None => None,
            },
        }
    }

    /// The TLS certificate a database access trusts (TOFU), and whether it can have one: a
    /// direct connection (no tunnel) that asks for TLS without checking a CA.
    #[must_use]
    pub const fn database_certificate(&self) -> Option<&HostKeyFingerprint> {
        match self {
            Self::MySql { certificate, .. }
            | Self::Postgres { certificate, .. }
            | Self::Mongo { certificate, .. } => certificate.as_ref(),
            _ => None,
        }
    }

    /// Whether a direct database connection pins its TLS certificate: `Preferred` or
    /// `Required`, without a tunnel (`VerifyIdentity` checks a public CA instead).
    #[must_use]
    pub const fn pins_database_certificate(&self) -> bool {
        match self {
            Self::MySql { tls, tunnel, .. }
            | Self::Postgres { tls, tunnel, .. }
            | Self::Mongo { tls, tunnel, .. } => {
                tunnel.is_none() && matches!(tls, TlsMode::Preferred | TlsMode::Required)
            }
            _ => false,
        }
    }

    /// The SSH tunnel of a database access.
    #[must_use]
    pub const fn tunnel(&self) -> Option<&SshTunnel> {
        match self {
            Self::MySql { tunnel, .. }
            | Self::Postgres { tunnel, .. }
            | Self::Mongo { tunnel, .. } => tunnel.as_ref(),
            _ => None,
        }
    }

    /// The bastion an SFTP access jumps through (`ProxyJump`).
    #[must_use]
    pub const fn sftp_jump(&self) -> Option<&SftpJump> {
        match self {
            Self::Sftp { jump, .. } => jump.as_ref(),
            _ => None,
        }
    }

    #[must_use]
    pub const fn port(&self) -> Option<Port> {
        match self {
            Self::MySql { port, .. }
            | Self::Postgres { port, .. }
            | Self::Sftp { port, .. }
            | Self::Ftp { port, .. }
            | Self::Mongo { port, .. }
            | Self::Redis { port, .. }
            | Self::Docker {
                transport: DockerTransport::Ssh { port, .. },
                ..
            } => Some(*port),
            Self::Local { .. } | Self::Docker { .. } => None,
        }
    }
}

/// The channel the data of an access travels through (the transit lock of the schematic).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransitChannel {
    /// SFTP.
    Ssh,
    /// A database reached through an SSH tunnel.
    SshTunnel,
    /// A database with mandatory TLS.
    Tls,
    /// A database with TLS when the server offers it (the default). Without a pinned
    /// certificate it may travel in clear ([`TransitSecurity::Open`]).
    TlsIfOffered,
    /// FTP over TLS (explicit or implicit).
    Ftps,
    /// FTP without TLS: credentials and files travel in clear.
    PlainFtp,
    /// A database with TLS disabled.
    PlainDatabase,
}

/// How safe the transit of an access is (the three states of the lock, SDD §14.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TransitSecurity {
    /// Encrypted to a server whose identity was checked (closed lock).
    Verified,
    /// Encrypted, but the certificate was never checked (closed lock with a warning).
    Unverified,
    /// In clear, or it may be (open lock).
    Open,
}

impl TransitChannel {
    /// Whether the channel itself can be encrypted. `TlsIfOffered` counts as encrypted here;
    /// [`Access::transit_security`] says whether it really is, and whether it is verified.
    #[must_use]
    pub const fn is_encrypted(self) -> bool {
        !matches!(self, Self::PlainFtp | Self::PlainDatabase)
    }
}

/// The protocol of an [`Access`]. A server has at most one access per kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum AccessKind {
    MySql,
    Postgres,
    Sftp,
    Ftp,
    Local,
    /// Docker engine (containers, read-only), and its volumes as a files source (RF-58).
    Docker,
    /// MongoDB (RF-56).
    Mongo,
    /// Redis (RF-57).
    Redis,
}

impl AccessKind {
    pub const ALL: [Self; 8] = [
        Self::MySql,
        Self::Postgres,
        Self::Sftp,
        Self::Ftp,
        Self::Local,
        Self::Docker,
        Self::Mongo,
        Self::Redis,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MySql => "mysql",
            Self::Postgres => "postgres",
            Self::Sftp => "sftp",
            Self::Ftp => "ftp",
            Self::Local => "local",
            Self::Docker => "docker",
            Self::Mongo => "mongo",
            Self::Redis => "redis",
        }
    }

    /// Can back up a database. A MySQL on this Mac is a `MySql` access on a local host;
    /// SQLite files (phase 3) will extend this.
    #[must_use]
    pub const fn supports_databases(self) -> bool {
        matches!(
            self,
            Self::MySql | Self::Postgres | Self::Mongo | Self::Redis
        )
    }

    /// Can log in with the user and password of another access of the server.
    #[must_use]
    pub const fn can_borrow_login(self) -> bool {
        matches!(
            self,
            Self::MySql | Self::Postgres | Self::Mongo | Self::Redis | Self::Ftp
        )
    }

    /// Can lend its user and password to the other accesses (the account of the server, in
    /// this order of preference: SFTP, then FTP).
    #[must_use]
    pub const fn can_lend_login(self) -> bool {
        matches!(self, Self::Sftp | Self::Ftp)
    }

    /// The accesses that lend their login, in order of preference.
    pub const LENDERS: [Self; 2] = [Self::Sftp, Self::Ftp];

    /// Can back up files (SFTP, FTP or Local).
    #[must_use]
    pub const fn supports_files(self) -> bool {
        matches!(self, Self::Sftp | Self::Ftp | Self::Local)
    }
}

impl fmt::Display for AccessKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{Host, KeyFilePath};

    fn db(tls: TlsMode, tunnel: bool) -> Access {
        Access::Postgres {
            port: Port::new(5432).unwrap(),
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/x/pg").unwrap(),
            tls,
            tunnel: tunnel.then(|| {
                SshTunnel::new(
                    Host::parse("bastion").unwrap(),
                    Port::SSH,
                    Username::new("jump").unwrap(),
                    SshAuth::PrivateKey {
                        path: KeyFilePath::new("~/.ssh/id_ed25519").unwrap(),
                        passphrase: None,
                    },
                    None,
                )
            }),
            certificate: None,
        }
    }

    #[test]
    fn transit_lock_per_access() {
        assert_eq!(
            db(TlsMode::Disabled, false).transit(),
            Some(TransitChannel::PlainDatabase)
        );
        assert_eq!(
            db(TlsMode::Disabled, true).transit(),
            Some(TransitChannel::SshTunnel)
        );
        assert_eq!(
            db(TlsMode::Required, false).transit(),
            Some(TransitChannel::Tls)
        );
        assert!(
            db(TlsMode::Preferred, false)
                .transit()
                .unwrap()
                .is_encrypted()
        );
        let ftp = |security| Access::Ftp {
            port: Port::new(21).unwrap(),
            user: Username::new("u").unwrap(),
            secret: SecretRef::new("arka/x/ftp").unwrap(),
            security,
            certificate: None,
        };
        assert!(!ftp(FtpSecurity::Plain).transit().unwrap().is_encrypted());
        assert_eq!(
            ftp(FtpSecurity::ImplicitTls).transit(),
            Some(TransitChannel::Ftps)
        );
        assert_eq!(Access::local().transit(), None);
        assert!(db(TlsMode::Disabled, true).tunnel().is_some());
        assert!(Access::local().tunnel().is_none());
    }
}
