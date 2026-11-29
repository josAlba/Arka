//! Actions on a container (SDD §6.8, RF-32): restart, stop, start and view its logs. Arka
//! still only *observes* in the monitor; an action is an explicit, confirmed command of the
//! user, recorded in the activity log (`ContainerActionPerformed`).

use std::fmt;

use super::ContainerName;
use crate::shared::DomainError;

/// What the user asked Docker to do with a container.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContainerAction {
    Start,
    Stop,
    Restart,
    /// Opening its logs (read-only, never stored): audited, not confirmed.
    ViewLogs,
    /// Paused by a backup of a volume it uses (RF-58, `pause_containers`): never a user
    /// action, always undone by [`Self::Unpause`] when the copy ends.
    Pause,
    /// Resumed after the copy of the volume (also when it failed or was cancelled).
    Unpause,
}

impl ContainerAction {
    pub const ALL: [Self; 6] = [
        Self::Start,
        Self::Stop,
        Self::Restart,
        Self::ViewLogs,
        Self::Pause,
        Self::Unpause,
    ];

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
            Self::ViewLogs => "view_logs",
            Self::Pause => "pause",
            Self::Unpause => "unpause",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, DomainError> {
        Self::ALL
            .into_iter()
            .find(|a| a.as_str() == raw)
            .ok_or_else(|| DomainError::invalid("container_action", format!("unknown '{raw}'")))
    }

    /// Changes the state of the container (everything but the logs).
    #[must_use]
    pub const fn changes_state(self) -> bool {
        !matches!(self, Self::ViewLogs)
    }

    /// Interrupts the service: the user types the container name (stop and restart).
    #[must_use]
    pub const fn needs_typed_name(self) -> bool {
        matches!(self, Self::Stop | Self::Restart)
    }

    /// Every action that changes the state needs an explicit confirmation naming the
    /// container (the dialog sends the name the user typed, or confirmed for `start`).
    pub fn authorize(
        self,
        container: &ContainerName,
        confirmation: Option<&str>,
    ) -> Result<(), DomainError> {
        if !self.changes_state() {
            return Ok(());
        }
        match confirmation.map(str::trim) {
            Some(typed) if typed == container.as_str() => Ok(()),
            _ => Err(DomainError::ContainerActionNotConfirmed(
                container.as_str().to_owned(),
            )),
        }
    }
}

impl fmt::Display for ContainerAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How an action ended (it stays in the activity log either way).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionOutcome {
    Done,
    /// The engine had nothing to do (already started or stopped: HTTP 304).
    AlreadyInState,
    Failed {
        /// Without secrets (Docker's message, at most 300 characters).
        message: String,
    },
}

impl ActionOutcome {
    #[must_use]
    pub fn failed(message: impl AsRef<str>) -> Self {
        Self::Failed {
            message: message.as_ref().chars().take(300).collect(),
        }
    }

    #[must_use]
    pub const fn is_failure(&self) -> bool {
        matches!(self, Self::Failed { .. })
    }

    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Done => "done",
            Self::AlreadyInState => "already_in_state",
            Self::Failed { .. } => "failed",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_changes_need_the_container_name() {
        let name = ContainerName::new("shop-db").unwrap();
        for action in [
            ContainerAction::Start,
            ContainerAction::Stop,
            ContainerAction::Restart,
        ] {
            assert!(action.authorize(&name, Some("shop-db")).is_ok());
            assert!(action.authorize(&name, Some(" shop-db ")).is_ok());
            assert_eq!(
                action.authorize(&name, Some("shop")),
                Err(DomainError::ContainerActionNotConfirmed("shop-db".into()))
            );
            assert!(action.authorize(&name, None).is_err());
        }
        assert!(ContainerAction::ViewLogs.authorize(&name, None).is_ok());
        assert!(ContainerAction::Stop.needs_typed_name());
        assert!(!ContainerAction::Start.needs_typed_name());
        for a in ContainerAction::ALL {
            assert_eq!(ContainerAction::parse(a.as_str()).unwrap(), a);
        }
        assert!(ContainerAction::parse("kill").is_err());
        assert_eq!(
            ActionOutcome::failed("x".repeat(500)),
            ActionOutcome::Failed {
                message: "x".repeat(300)
            }
        );
    }
}
