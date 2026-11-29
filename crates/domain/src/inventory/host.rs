//! Network address of a server.

use std::fmt;
use std::net::IpAddr;

use crate::shared::DomainError;

/// An IP address, a DNS host name, or this machine (`localhost`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Host(HostKind);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum HostKind {
    Localhost,
    Ip(IpAddr),
    Name(String),
}

impl Host {
    /// Parses `10.0.0.12`, `::1`, `web01.example.com` or `localhost`.
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        let raw = raw.trim();
        if raw.eq_ignore_ascii_case("localhost") {
            return Ok(Self::localhost());
        }
        let unbracketed = raw
            .strip_prefix('[')
            .and_then(|r| r.strip_suffix(']'))
            .unwrap_or(raw);
        if let Ok(ip) = unbracketed.parse::<IpAddr>() {
            return Ok(Self(HostKind::Ip(ip)));
        }
        validate_dns_name(raw)?;
        Ok(Self(HostKind::Name(raw.to_ascii_lowercase())))
    }

    /// The host of a server: an empty `raw` is `localhost` when every access reaches only
    /// this computer (`Local`, the Docker of this Mac); with a network access it is required.
    pub fn of_server(raw: &str, accesses: &[super::Access]) -> Result<Self, DomainError> {
        if raw.trim().is_empty()
            && !accesses.is_empty()
            && accesses.iter().all(super::Access::is_on_this_machine)
        {
            return Ok(Self::localhost());
        }
        Self::parse(raw)
    }

    #[must_use]
    pub const fn localhost() -> Self {
        Self(HostKind::Localhost)
    }

    /// `127.0.0.1`: where a database listens on the server itself, seen through an SSH tunnel.
    #[must_use]
    pub const fn loopback() -> Self {
        Self(HostKind::Ip(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST)))
    }

    /// `true` for `localhost` and loopback addresses.
    #[must_use]
    pub fn is_local(&self) -> bool {
        match &self.0 {
            HostKind::Localhost => true,
            HostKind::Ip(ip) => ip.is_loopback(),
            HostKind::Name(_) => false,
        }
    }

    #[must_use]
    pub fn as_ip(&self) -> Option<IpAddr> {
        match self.0 {
            HostKind::Ip(ip) => Some(ip),
            _ => None,
        }
    }
}

fn validate_dns_name(name: &str) -> Result<(), DomainError> {
    let err = |reason: &str| DomainError::invalid("host", format!("'{name}': {reason}"));
    if name.is_empty() {
        return Err(err("must not be empty"));
    }
    if name.len() > 253 {
        return Err(err("must be at most 253 characters"));
    }
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err(err("each label must be 1..=63 characters"));
        }
        if !label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(err("only letters, digits, '-' and '_' are allowed"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(err("labels cannot start or end with '-'"));
        }
    }
    Ok(())
}

impl fmt::Display for Host {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            HostKind::Localhost => f.write_str("localhost"),
            HostKind::Ip(ip) => write!(f, "{ip}"),
            HostKind::Name(name) => f.write_str(name),
        }
    }
}

impl TryFrom<&str> for Host {
    type Error = DomainError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::parse(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inventory::{Access, DockerTransport, MonitoringMode, SocketPath};

    #[test]
    fn an_empty_host_is_this_machine_only_with_local_accesses() {
        let docker_here = Access::Docker {
            transport: DockerTransport::Local {
                socket: SocketPath::standard(),
            },
            monitoring: MonitoringMode::OnDemand,
        };
        let local = [Access::local(), docker_here];
        assert_eq!(Host::of_server("  ", &local).unwrap(), Host::localhost());
        assert_eq!(
            Host::of_server("mac.lan", &local).unwrap().to_string(),
            "mac.lan"
        );
        // With a network access (or none yet) the host is required.
        let docker_ssh = Access::Docker {
            transport: DockerTransport::SftpCredentials {
                socket: SocketPath::standard(),
            },
            monitoring: MonitoringMode::OnDemand,
        };
        assert!(Host::of_server("", &[Access::local(), docker_ssh]).is_err());
        assert!(Host::of_server("", &[]).is_err());
    }

    #[test]
    fn parses_ips_names_and_localhost() {
        assert_eq!(Host::parse("10.0.0.12").unwrap().to_string(), "10.0.0.12");
        assert_eq!(Host::parse("[::1]").unwrap().to_string(), "::1");
        assert!(Host::parse("::1").unwrap().is_local());
        assert_eq!(
            Host::parse("Web01.Example.com").unwrap().to_string(),
            "web01.example.com"
        );
        assert_eq!(Host::parse("LOCALHOST").unwrap(), Host::localhost());
        assert!(Host::localhost().is_local());
    }

    #[test]
    fn rejects_invalid_names() {
        for bad in ["", "-web", "web..com", "we b", "a/b", &"a".repeat(64)] {
            assert!(Host::parse(bad).is_err(), "{bad} should be rejected");
        }
    }
}
