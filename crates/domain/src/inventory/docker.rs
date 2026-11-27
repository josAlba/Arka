//! The Docker access of a server (SDD §6.2, ADR-010): how Arka reads its Docker engine and
//! whether it watches its containers.

use std::fmt;

use super::{HostKeyFingerprint, Port, SshAuth, Username};
use crate::shared::DomainError;

/// Path of the Docker socket (`/var/run/docker.sock`, or the one of a rootless Docker).
/// Absolute, without `..`, control characters or spaces at the ends.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SocketPath(String);

impl SocketPath {
    /// The socket of a standard Docker installation.
    pub const DEFAULT: &'static str = "/var/run/docker.sock";

    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        if !raw.starts_with('/') {
            return Err(DomainError::invalid(
                "docker_socket",
                "must be an absolute path",
            ));
        }
        if raw.len() > 512 {
            return Err(DomainError::invalid(
                "docker_socket",
                "must be at most 512 characters",
            ));
        }
        if raw.chars().any(char::is_control) || raw.split('/').any(|part| part == "..") {
            return Err(DomainError::invalid(
                "docker_socket",
                "must not contain '..' or control characters",
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    /// `/var/run/docker.sock`.
    #[must_use]
    pub fn standard() -> Self {
        Self(Self::DEFAULT.to_owned())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SocketPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// How the Docker engine of a server is reached (always read-only, ADR-010).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DockerTransport {
    /// Its own SSH login: the socket is forwarded with `direct-streamlocal`.
    Ssh {
        port: Port,
        user: Username,
        auth: SshAuth,
        /// Trusted on first use, like SFTP.
        host_key: Option<HostKeyFingerprint>,
        socket: SocketPath,
    },
    /// The login, the secrets and the trusted host key of the server's SFTP access ("Usar
    /// las credenciales SFTP"): nothing is duplicated, and changing the SFTP password also
    /// changes this one. The SFTP access cannot be removed while this transport uses it.
    SftpCredentials { socket: SocketPath },
    /// The Docker of this Mac.
    Local { socket: SocketPath },
}

impl DockerTransport {
    #[must_use]
    pub const fn socket(&self) -> &SocketPath {
        match self {
            Self::Ssh { socket, .. }
            | Self::SftpCredentials { socket }
            | Self::Local { socket } => socket,
        }
    }

    /// Whether it travels through SSH (its own login or the SFTP one).
    #[must_use]
    pub const fn is_ssh(&self) -> bool {
        !matches!(self, Self::Local { .. })
    }
}

/// Whether Arka watches the containers of a server (SDD §10.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum MonitoringMode {
    /// No connection at all: the last known inventory is shown, frozen.
    Off,
    /// Connected only while someone looks at the server (the default).
    #[default]
    OnDemand,
    /// Also a light check every 60 s in the background (alerts).
    Always,
}

impl MonitoringMode {
    pub const ALL: [Self; 3] = [Self::Off, Self::OnDemand, Self::Always];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::OnDemand => "on_demand",
            Self::Always => "always",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        Self::ALL
            .into_iter()
            .find(|m| m.as_str() == raw)
            .ok_or_else(|| DomainError::invalid("monitoring_mode", format!("unknown '{raw}'")))
    }

    /// Whether any connection may be opened in this mode.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Off)
    }
}

impl fmt::Display for MonitoringMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn socket_paths_are_absolute_and_clean() {
        assert_eq!(
            SocketPath::new(" /run/user/1000/docker.sock ")
                .unwrap()
                .as_str(),
            "/run/user/1000/docker.sock"
        );
        assert!(SocketPath::new("docker.sock").is_err());
        assert!(SocketPath::new("/var/../etc/shadow").is_err());
        assert!(SocketPath::new("/var/run/\u{0}x").is_err());
        assert_eq!(SocketPath::standard().as_str(), SocketPath::DEFAULT);
    }

    #[test]
    fn monitoring_modes_roundtrip() {
        for mode in MonitoringMode::ALL {
            assert_eq!(MonitoringMode::parse(mode.as_str()).unwrap(), mode);
        }
        assert!(MonitoringMode::parse("sometimes").is_err());
        assert_eq!(MonitoringMode::default(), MonitoringMode::OnDemand);
        assert!(!MonitoringMode::Off.is_active());
    }
}
