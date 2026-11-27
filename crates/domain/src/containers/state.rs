//! States of a container and of the Docker engine (SDD §6.8, §14.8).

use chrono::{DateTime, Utc};

use crate::shared::DomainError;

/// State of a container as Docker reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerState {
    Created,
    Running,
    Paused,
    Restarting,
    /// Stopped with its exit code (`≥ 0`) and whether the kernel killed it for memory.
    Exited {
        code: i32,
        oom_killed: bool,
    },
    /// Docker could not stop or remove it cleanly (also `removing`).
    Dead,
}

impl ContainerState {
    /// `Exited { code }` only with `code ≥ 0` (invariant).
    pub fn exited(code: i32, oom_killed: bool) -> Result<Self, DomainError> {
        if code < 0 {
            return Err(DomainError::invalid("exit_code", "must be ≥ 0"));
        }
        Ok(Self::Exited { code, oom_killed })
    }

    /// The `State` of the API / `docker ps` (`running`, `exited`…). The exit code and the
    /// OOM flag come apart (the list does not carry them).
    pub fn parse(raw: &str, exit_code: Option<i32>, oom_killed: bool) -> Result<Self, DomainError> {
        Ok(match raw.trim().to_ascii_lowercase().as_str() {
            "created" => Self::Created,
            "running" => Self::Running,
            "paused" => Self::Paused,
            "restarting" => Self::Restarting,
            "exited" => Self::exited(exit_code.unwrap_or(0).max(0), oom_killed)?,
            "dead" | "removing" => Self::Dead,
            other => {
                return Err(DomainError::invalid(
                    "container_state",
                    format!("unknown '{other}'"),
                ));
            }
        })
    }

    /// Stable name (`exited` for every exit code).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Running => "running",
            Self::Paused => "paused",
            Self::Restarting => "restarting",
            Self::Exited { .. } => "exited",
            Self::Dead => "dead",
        }
    }

    #[must_use]
    pub const fn is_running(self) -> bool {
        matches!(self, Self::Running)
    }

    /// Stopped with an error: exit code ≠ 0, OOM or `Dead` (§14.8 "Detenido con error").
    #[must_use]
    pub const fn is_failure(self) -> bool {
        match self {
            Self::Exited { code, oom_killed } => code != 0 || oom_killed,
            Self::Dead => true,
            _ => false,
        }
    }
}

/// Result of the container's healthcheck (`None` = it has none).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ContainerHealth {
    #[default]
    None,
    Starting,
    Healthy,
    Unhealthy,
}

impl ContainerHealth {
    pub const ALL: [Self; 4] = [Self::None, Self::Starting, Self::Healthy, Self::Unhealthy];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Starting => "starting",
            Self::Healthy => "healthy",
            Self::Unhealthy => "unhealthy",
        }
    }

    /// `healthy`, `unhealthy`, `starting`, `none` or empty.
    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "" | "none" => Ok(Self::None),
            "starting" | "health: starting" => Ok(Self::Starting),
            "healthy" => Ok(Self::Healthy),
            "unhealthy" => Ok(Self::Unhealthy),
            other => Err(DomainError::invalid(
                "container_health",
                format!("unknown '{other}'"),
            )),
        }
    }
}

/// What the Containers tab shows for a container (SDD §14.8 "Estados de un contenedor").
/// The UI never computes it: the queries do, with [`ContainerStatus::of`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ContainerStatus {
    /// Monitoring off or paused, Docker unreachable or the server offline.
    NoData,
    /// `Exited` with code 0.
    Stopped,
    Paused,
    /// `Running` and healthy (or without healthcheck).
    Running,
    /// `Created`, or `Running` with health `Starting`.
    Starting,
    /// `Unhealthy`, `Restarting` or in a restart loop.
    Degraded,
    /// `Exited` with code ≠ 0, OOM or `Dead`.
    Failed,
}

impl ContainerStatus {
    /// The status of a container from its last observation.
    #[must_use]
    pub const fn of(state: ContainerState, health: ContainerHealth, restart_loop: bool) -> Self {
        if state.is_failure() {
            return Self::Failed;
        }
        if restart_loop
            || matches!(state, ContainerState::Restarting)
            || matches!(health, ContainerHealth::Unhealthy)
        {
            return Self::Degraded;
        }
        match state {
            ContainerState::Created => Self::Starting,
            ContainerState::Running if matches!(health, ContainerHealth::Starting) => {
                Self::Starting
            }
            ContainerState::Running => Self::Running,
            ContainerState::Paused => Self::Paused,
            _ => Self::Stopped,
        }
    }

    /// Priority of an aggregated line (folded server or project, §14.8): failed > degraded
    /// > starting > running > paused > stopped > no data.
    #[must_use]
    pub fn worst(statuses: impl IntoIterator<Item = Self>) -> Option<Self> {
        statuses.into_iter().max()
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoData => "no_data",
            Self::Stopped => "stopped",
            Self::Paused => "paused",
            Self::Running => "running",
            Self::Starting => "starting",
            Self::Degraded => "degraded",
            Self::Failed => "failed",
        }
    }

    /// A problem worth an amber or red badge.
    #[must_use]
    pub const fn is_problem(self) -> bool {
        matches!(self, Self::Degraded | Self::Failed)
    }
}

/// Why the Docker engine could not be read (shown on the server node, §14.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UnreachableKind {
    /// The SSH login was rejected.
    Credentials,
    /// The host key changed or was never confirmed (TOFU).
    HostKey,
    /// The user may not open the socket.
    SocketPermission,
    /// No socket at that path: Docker stopped or not installed.
    DockerStopped,
    /// `AllowStreamLocalForwarding no` and no `docker` CLI to fall back to.
    ForwardingForbidden,
    /// Network error or timeout.
    Network,
    /// The engine answered with an error.
    Api,
}

impl UnreachableKind {
    pub const ALL: [Self; 7] = [
        Self::Credentials,
        Self::HostKey,
        Self::SocketPermission,
        Self::DockerStopped,
        Self::ForwardingForbidden,
        Self::Network,
        Self::Api,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Credentials => "credentials",
            Self::HostKey => "host_key",
            Self::SocketPermission => "socket_permission",
            Self::DockerStopped => "docker_stopped",
            Self::ForwardingForbidden => "forwarding_forbidden",
            Self::Network => "network",
            Self::Api => "api",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        Self::ALL
            .into_iter()
            .find(|k| k.as_str() == raw)
            .ok_or_else(|| DomainError::invalid("unreachable_kind", format!("unknown '{raw}'")))
    }
}

/// [`UnreachableKind`] plus a short technical detail (never a secret).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UnreachableReason {
    kind: UnreachableKind,
    detail: String,
}

impl UnreachableReason {
    /// The detail is cut to 300 characters and stripped of control characters.
    #[must_use]
    pub fn new(kind: UnreachableKind, detail: impl AsRef<str>) -> Self {
        let detail = detail
            .as_ref()
            .chars()
            .filter(|c| !c.is_control())
            .take(300)
            .collect::<String>()
            .trim()
            .to_owned();
        Self { kind, detail }
    }

    #[must_use]
    pub const fn kind(&self) -> UnreachableKind {
        self.kind
    }

    #[must_use]
    pub fn detail(&self) -> &str {
        &self.detail
    }
}

/// Whether the Docker engine of a server answers.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub enum DockerReachability {
    /// Never observed.
    #[default]
    Unknown,
    Reachable {
        engine_version: String,
    },
    Unreachable {
        since: DateTime<Utc>,
        reason: UnreachableReason,
    },
}

impl DockerReachability {
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::Reachable { .. } => "reachable",
            Self::Unreachable { .. } => "unreachable",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_parse_like_docker() {
        assert_eq!(
            ContainerState::parse("exited", Some(137), true).unwrap(),
            ContainerState::Exited {
                code: 137,
                oom_killed: true
            }
        );
        assert_eq!(
            ContainerState::parse("removing", None, false).unwrap(),
            ContainerState::Dead
        );
        assert!(ContainerState::parse("sleeping", None, false).is_err());
        assert!(ContainerState::exited(-1, false).is_err());
        assert_eq!(
            ContainerHealth::parse("unhealthy").unwrap(),
            ContainerHealth::Unhealthy
        );
    }

    #[test]
    fn status_follows_the_table_of_the_tab() {
        use ContainerHealth as H;
        use ContainerState as S;
        use ContainerStatus as St;
        assert_eq!(St::of(S::Running, H::None, false), St::Running);
        assert_eq!(St::of(S::Running, H::Healthy, false), St::Running);
        assert_eq!(St::of(S::Running, H::Starting, false), St::Starting);
        assert_eq!(St::of(S::Created, H::None, false), St::Starting);
        assert_eq!(St::of(S::Running, H::Unhealthy, false), St::Degraded);
        assert_eq!(St::of(S::Restarting, H::None, false), St::Degraded);
        assert_eq!(St::of(S::Running, H::None, true), St::Degraded);
        let exited = |code, oom| S::Exited {
            code,
            oom_killed: oom,
        };
        assert_eq!(St::of(exited(0, false), H::None, false), St::Stopped);
        assert_eq!(St::of(exited(1, false), H::None, false), St::Failed);
        assert_eq!(St::of(exited(0, true), H::None, false), St::Failed);
        assert_eq!(St::of(S::Dead, H::None, false), St::Failed);
        assert_eq!(St::of(S::Paused, H::None, false), St::Paused);
    }

    #[test]
    fn aggregated_priority() {
        use ContainerStatus as St;
        assert_eq!(
            St::worst([St::Running, St::Failed, St::Degraded]),
            Some(St::Failed)
        );
        assert_eq!(St::worst([St::Stopped, St::Paused]), Some(St::Paused));
        assert_eq!(St::worst([St::NoData, St::Stopped]), Some(St::Stopped));
        assert_eq!(St::worst([]), None);
    }

    #[test]
    fn reasons_are_short_and_clean() {
        let r = UnreachableReason::new(UnreachableKind::Api, format!("a\u{7}b{}", "x".repeat(400)));
        assert!(r.detail().starts_with("ab"));
        assert_eq!(r.detail().chars().count(), 300);
        for k in UnreachableKind::ALL {
            assert_eq!(UnreachableKind::parse(k.as_str()).unwrap(), k);
        }
    }
}
