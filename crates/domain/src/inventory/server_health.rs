//! Last known reachability of a server.

/// Health of a server as observed by the health probes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ServerHealth {
    Online,
    Degraded,
    Offline,
    #[default]
    Unknown,
}

impl ServerHealth {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Online => "online",
            Self::Degraded => "degraded",
            Self::Offline => "offline",
            Self::Unknown => "unknown",
        }
    }
}
