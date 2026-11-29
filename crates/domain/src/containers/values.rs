//! Value objects of the Containers context (SDD §6.8, §6.9).

use std::fmt;
use std::hash::{Hash, Hasher};
use std::str::FromStr;

use uuid::Uuid;

use crate::shared::DomainError;
use crate::shared::text::text_newtype;

/// Docker id of a container: 64 lowercase hex characters (the API and `--no-trunc`).
/// It changes every time the container is recreated, so groups never use it (§6.9).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContainerId(String);

impl ContainerId {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim().to_ascii_lowercase();
        if raw.len() != 64 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(DomainError::invalid(
                "container_id",
                "must be 64 hexadecimal characters",
            ));
        }
        Ok(Self(raw))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The 12 first characters, as `docker ps` shows them.
    #[must_use]
    pub fn short(&self) -> &str {
        &self.0[..12]
    }
}

impl fmt::Display for ContainerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Identifier of a [`super::ContainerGroup`] (UUID v7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContainerGroupId(Uuid);

impl ContainerGroupId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::now_v7())
    }

    #[must_use]
    pub const fn from_uuid(uuid: Uuid) -> Self {
        Self(uuid)
    }
}

impl Default for ContainerGroupId {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Display for ContainerGroupId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&self.0, f)
    }
}

impl FromStr for ContainerGroupId {
    type Err = DomainError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Uuid::parse_str(s.trim())
            .map(Self)
            .map_err(|e| DomainError::invalid("container_group_id", e.to_string()))
    }
}

/// Name of a container (`shop-db`), without the leading `/` of the API. Unique per Docker
/// engine; stable across recreations (`docker compose up`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContainerName(String);

impl ContainerName {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        let raw = raw.strip_prefix('/').unwrap_or(raw);
        let valid_first = raw
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let valid_rest = raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if !valid_first || !valid_rest || raw.len() > 255 {
            return Err(DomainError::invalid(
                "container_name",
                "must be 1..=255 characters [a-zA-Z0-9_.-] starting with a letter or digit",
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ContainerName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// Name of a Docker volume (`shop_data`), as `docker volume create` accepts it (RF-58).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DockerVolumeName(String);

impl DockerVolumeName {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let raw = raw.as_ref().trim();
        let valid_first = raw
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let valid_rest = raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'));
        if !valid_first || !valid_rest || raw.len() > 255 {
            return Err(DomainError::invalid(
                "docker_volume",
                "must be 1..=255 characters [a-zA-Z0-9_.-] starting with a letter or digit",
            ));
        }
        Ok(Self(raw.to_owned()))
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for DockerVolumeName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

text_newtype!(
    /// Image of a container as Docker reports it (`mysql:8.4`, `ghcr.io/acme/api:2.1`).
    ImageRef,
    "image",
    512
);

text_newtype!(
    /// A compose project: the label `com.docker.compose.project` (`shop`).
    ComposeProject,
    "compose_project",
    255
);

text_newtype!(
    /// A compose service: the label `com.docker.compose.service` (`db`).
    ComposeService,
    "compose_service",
    255
);

text_newtype!(
    /// Name of a container group (`Tienda online`). Unique ignoring case (checked by the
    /// application, it needs the repository).
    ContainerGroupName,
    "container_group_name",
    48
);

/// A glob over container names or images (`db-*`, `*postgres*`). Unlike file globs, `*`
/// also crosses `/` (`*postgres*` matches `ghcr.io/acme/postgres:16`).
#[derive(Debug, Clone)]
pub struct NamePattern {
    pattern: String,
    matcher: globset::GlobMatcher,
}

impl NamePattern {
    pub fn new(raw: impl AsRef<str>) -> Result<Self, DomainError> {
        let pattern = raw.as_ref().trim();
        if pattern.is_empty() || pattern.len() > 255 || pattern.chars().any(char::is_control) {
            return Err(DomainError::invalid(
                "pattern",
                "must be 1..=255 characters without control characters",
            ));
        }
        let matcher = globset::GlobBuilder::new(pattern)
            .literal_separator(false)
            .build()
            .map_err(|e| DomainError::invalid("pattern", e.to_string()))?
            .compile_matcher();
        Ok(Self {
            pattern: pattern.to_owned(),
            matcher,
        })
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.pattern
    }

    #[must_use]
    pub fn is_match(&self, value: &str) -> bool {
        self.matcher.is_match(value)
    }
}

impl PartialEq for NamePattern {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
    }
}

impl Eq for NamePattern {}

impl Hash for NamePattern {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.pattern.hash(state);
    }
}

impl fmt::Display for NamePattern {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.pattern)
    }
}

/// Protocol of a published port.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PortProtocol {
    Tcp,
    Udp,
    Sctp,
}

impl PortProtocol {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
            Self::Sctp => "sctp",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "tcp" | "" => Ok(Self::Tcp),
            "udp" => Ok(Self::Udp),
            "sctp" => Ok(Self::Sctp),
            other => Err(DomainError::invalid(
                "port_protocol",
                format!("unknown '{other}'"),
            )),
        }
    }
}

/// A port of a container, published on the host (`public`) or only exposed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PublishedPort {
    pub private: u16,
    pub public: Option<u16>,
    pub protocol: PortProtocol,
}

impl fmt::Display for PublishedPort {
    /// `8080→80/tcp` or `80/tcp`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(public) = self.public {
            write!(f, "{public}→")?;
        }
        write!(f, "{}/{}", self.private, self.protocol.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "4f1c2e0a9b8d7c6e5f4a3b2c1d0e9f8a7b6c5d4e3f2a1b0c9d8e7f6a5b4c3d2e";

    #[test]
    fn container_ids_are_full_hex() {
        let id = ContainerId::new(ID.to_uppercase()).unwrap();
        assert_eq!(id.as_str(), ID);
        assert_eq!(id.short(), &ID[..12]);
        assert!(ContainerId::new(&ID[..12]).is_err());
        assert!(ContainerId::new(format!("{}z", &ID[..63])).is_err());
    }

    #[test]
    fn container_names_follow_docker() {
        assert_eq!(ContainerName::new("/shop-db").unwrap().as_str(), "shop-db");
        assert!(ContainerName::new("shop_db.1").is_ok());
        assert!(ContainerName::new("-x").is_err());
        assert!(ContainerName::new("a b").is_err());
        assert!(ContainerName::new("").is_err());
    }

    #[test]
    fn patterns_cross_slashes() {
        let p = NamePattern::new("*postgres*").unwrap();
        assert!(p.is_match("ghcr.io/acme/postgres:16"));
        assert!(!p.is_match("mysql:8.4"));
        assert!(NamePattern::new("db-[").is_err());
        assert!(NamePattern::new(" ").is_err());
        assert_eq!(
            NamePattern::new("db-*").unwrap(),
            NamePattern::new(" db-* ").unwrap()
        );
    }

    #[test]
    fn group_names_are_bounded() {
        assert!(ContainerGroupName::new("Tienda online").is_ok());
        assert!(ContainerGroupName::new("x".repeat(49)).is_err());
    }

    #[test]
    fn ports_render_like_docker() {
        let p = PublishedPort {
            private: 80,
            public: Some(8080),
            protocol: PortProtocol::Tcp,
        };
        assert_eq!(p.to_string(), "8080→80/tcp");
        assert_eq!(PortProtocol::parse("UDP").unwrap(), PortProtocol::Udp);
    }

    #[test]
    fn group_ids_roundtrip() {
        let id = ContainerGroupId::new();
        assert_eq!(id.to_string().parse::<ContainerGroupId>().unwrap(), id);
        assert!("x".parse::<ContainerGroupId>().is_err());
    }
}
