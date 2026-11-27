//! The ways to reach a server.

use std::fmt;

use super::{
    DockerTransport, FtpSecurity, HostKeyFingerprint, MonitoringMode, Port, SecretRef, SshAuth,
    SshTunnel, TlsMode,
};
use crate::shared::text::text_newtype;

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
    },
    Postgres {
        port: Port,
        user: Username,
        secret: SecretRef,
        tls: TlsMode,
        tunnel: Option<SshTunnel>,
    },
    Sftp {
        port: Port,
        user: Username,
        auth: SshAuth,
        host_key: Option<HostKeyFingerprint>,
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
    /// Files or databases of this same Mac.
    Local,
    /// The Docker engine of the server, read-only (ADR-010). Not a backup resource.
    Docker {
        transport: DockerTransport,
        monitoring: MonitoringMode,
    },
}

impl Access {
    #[must_use]
    pub const fn kind(&self) -> AccessKind {
        match self {
            Self::MySql { .. } => AccessKind::MySql,
            Self::Postgres { .. } => AccessKind::Postgres,
            Self::Sftp { .. } => AccessKind::Sftp,
            Self::Ftp { .. } => AccessKind::Ftp,
            Self::Local => AccessKind::Local,
            Self::Docker { .. } => AccessKind::Docker,
        }
    }

    /// How the data of this access travels to this Mac (SDD §14.3, "candado de tránsito").
    /// `None` for this same Mac (nothing crosses the network).
    #[must_use]
    pub const fn transit(&self) -> Option<TransitChannel> {
        match self {
            Self::MySql { tls, tunnel, .. } | Self::Postgres { tls, tunnel, .. } => {
                Some(if tunnel.is_some() {
                    TransitChannel::SshTunnel
                } else {
                    match tls {
                        TlsMode::Disabled => TransitChannel::PlainDatabase,
                        TlsMode::Preferred => TransitChannel::TlsIfOffered,
                        TlsMode::Required | TlsMode::VerifyIdentity => TransitChannel::Tls,
                    }
                })
            }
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
            Self::Local => None,
        }
    }

    /// The SSH tunnel of a database access.
    #[must_use]
    pub const fn tunnel(&self) -> Option<&SshTunnel> {
        match self {
            Self::MySql { tunnel, .. } | Self::Postgres { tunnel, .. } => tunnel.as_ref(),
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
            | Self::Docker {
                transport: DockerTransport::Ssh { port, .. },
                ..
            } => Some(*port),
            Self::Local | Self::Docker { .. } => None,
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
    /// A database with TLS when the server offers it (the default).
    TlsIfOffered,
    /// FTP over TLS (explicit or implicit).
    Ftps,
    /// FTP without TLS: credentials and files travel in clear.
    PlainFtp,
    /// A database with TLS disabled.
    PlainDatabase,
}

impl TransitChannel {
    /// Whether the connection is encrypted (closed lock). `TlsIfOffered` counts as encrypted:
    /// only an explicitly disabled TLS opens the lock (SDD §14.3).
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
    /// Docker engine (containers, read-only). Not a backup resource in phase 2.
    Docker,
}

impl AccessKind {
    pub const ALL: [Self; 6] = [
        Self::MySql,
        Self::Postgres,
        Self::Sftp,
        Self::Ftp,
        Self::Local,
        Self::Docker,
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
        }
    }

    /// Can back up a database. A MySQL on this Mac is a `MySql` access on a local host;
    /// SQLite files (phase 3) will extend this.
    #[must_use]
    pub const fn supports_databases(self) -> bool {
        matches!(self, Self::MySql | Self::Postgres)
    }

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
        assert_eq!(Access::Local.transit(), None);
        assert!(db(TlsMode::Disabled, true).tunnel().is_some());
        assert!(Access::Local.tunnel().is_none());
    }
}
