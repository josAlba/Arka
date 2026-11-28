//! Domain events of the Containers context (SDD §6.8, §6.9). They travel as
//! [`crate::DomainEvent::Containers`].

use chrono::{DateTime, Utc};

use super::{
    ActionOutcome, ComposeProject, ContainerAction, ContainerGroupId, ContainerGroupName,
    ContainerHealth, ContainerId, ContainerName, ContainerState, ImageRef, UnreachableReason,
};
use crate::inventory::MonitoringMode;
use crate::shared::{Appearance, IdentityColor, ServerId};

/// Something that happened to the containers of a server, to its monitoring or to a group.
/// Every variant carries `occurred_at`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContainerEvent {
    // --- ContainerInventory: only transitions (an identical observation emits nothing) ----
    ContainerDiscovered {
        server_id: ServerId,
        container_id: ContainerId,
        name: ContainerName,
        image: ImageRef,
        project: Option<ComposeProject>,
        state: ContainerState,
        health: ContainerHealth,
        /// Part of the first observation of the server (the activity log skips those).
        initial: bool,
        occurred_at: DateTime<Utc>,
    },
    /// The container disappeared and another one with the same name appeared in the same
    /// observation (`docker compose up`, an update): its group follows the name.
    ContainerRecreated {
        server_id: ServerId,
        previous_id: ContainerId,
        container_id: ContainerId,
        name: ContainerName,
        image: ImageRef,
        occurred_at: DateTime<Utc>,
    },
    ContainerStateChanged {
        server_id: ServerId,
        container_id: ContainerId,
        name: ContainerName,
        from: ContainerState,
        to: ContainerState,
        occurred_at: DateTime<Utc>,
    },
    ContainerHealthChanged {
        server_id: ServerId,
        container_id: ContainerId,
        name: ContainerName,
        from: ContainerHealth,
        to: ContainerHealth,
        occurred_at: DateTime<Utc>,
    },
    /// 3 or more restarts within 10 minutes. Emitted once until the loop calms down.
    ContainerRestartLoopDetected {
        server_id: ServerId,
        container_id: ContainerId,
        name: ContainerName,
        restarts: u32,
        occurred_at: DateTime<Utc>,
    },
    ContainerVanished {
        server_id: ServerId,
        container_id: ContainerId,
        name: ContainerName,
        occurred_at: DateTime<Utc>,
    },
    DockerUnreachable {
        server_id: ServerId,
        reason: UnreachableReason,
        occurred_at: DateTime<Utc>,
    },
    DockerReachable {
        server_id: ServerId,
        engine_version: String,
        /// It was unreachable before (not the first observation).
        recovered: bool,
        occurred_at: DateTime<Utc>,
    },
    /// The inventory was saved (after a change, or every few minutes so its date stays
    /// fresh). Not written to the activity log.
    ContainerInventoryObserved {
        server_id: ServerId,
        containers: u32,
        running: u32,
        occurred_at: DateTime<Utc>,
    },
    /// A confirmed action of the user (restart, stop, start) or opened logs (audit, RF-32).
    ContainerActionPerformed {
        server_id: ServerId,
        container_id: ContainerId,
        name: ContainerName,
        action: ContainerAction,
        outcome: ActionOutcome,
        occurred_at: DateTime<Utc>,
    },

    // --- Server: `server.set_container_monitoring(mode)` ---------------------------------
    ContainerMonitoringChanged {
        server_id: ServerId,
        from: MonitoringMode,
        to: MonitoringMode,
        occurred_at: DateTime<Utc>,
    },

    // --- ContainerGroup: configuration audit ---------------------------------------------
    ContainerGroupCreated {
        group_id: ContainerGroupId,
        name: ContainerGroupName,
        color: IdentityColor,
        occurred_at: DateTime<Utc>,
    },
    ContainerGroupRenamed {
        group_id: ContainerGroupId,
        previous: ContainerGroupName,
        name: ContainerGroupName,
        occurred_at: DateTime<Utc>,
    },
    /// Colour and icon (`appearance.color` is always `Some`: a group has a colour).
    ContainerGroupAppearanceChanged {
        group_id: ContainerGroupId,
        previous: Appearance,
        appearance: Appearance,
        occurred_at: DateTime<Utc>,
    },
    /// The whole list of groups, in its new order.
    ContainerGroupsReordered {
        order: Vec<ContainerGroupId>,
        occurred_at: DateTime<Utc>,
    },
    ContainerGroupSelectorsChanged {
        group_id: ContainerGroupId,
        name: ContainerGroupName,
        selectors: u32,
        occurred_at: DateTime<Utc>,
    },
    ContainerGroupDeleted {
        group_id: ContainerGroupId,
        name: ContainerGroupName,
        occurred_at: DateTime<Utc>,
    },
}

impl ContainerEvent {
    #[must_use]
    pub const fn occurred_at(&self) -> DateTime<Utc> {
        match self {
            Self::ContainerDiscovered { occurred_at, .. }
            | Self::ContainerRecreated { occurred_at, .. }
            | Self::ContainerStateChanged { occurred_at, .. }
            | Self::ContainerHealthChanged { occurred_at, .. }
            | Self::ContainerRestartLoopDetected { occurred_at, .. }
            | Self::ContainerVanished { occurred_at, .. }
            | Self::DockerUnreachable { occurred_at, .. }
            | Self::DockerReachable { occurred_at, .. }
            | Self::ContainerInventoryObserved { occurred_at, .. }
            | Self::ContainerMonitoringChanged { occurred_at, .. }
            | Self::ContainerGroupCreated { occurred_at, .. }
            | Self::ContainerGroupRenamed { occurred_at, .. }
            | Self::ContainerGroupAppearanceChanged { occurred_at, .. }
            | Self::ContainerGroupsReordered { occurred_at, .. }
            | Self::ContainerGroupSelectorsChanged { occurred_at, .. }
            | Self::ContainerGroupDeleted { occurred_at, .. }
            | Self::ContainerActionPerformed { occurred_at, .. } => *occurred_at,
        }
    }

    /// Stable event type name (`event.kind` in the outbox).
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::ContainerDiscovered { .. } => "ContainerDiscovered",
            Self::ContainerRecreated { .. } => "ContainerRecreated",
            Self::ContainerStateChanged { .. } => "ContainerStateChanged",
            Self::ContainerHealthChanged { .. } => "ContainerHealthChanged",
            Self::ContainerRestartLoopDetected { .. } => "ContainerRestartLoopDetected",
            Self::ContainerVanished { .. } => "ContainerVanished",
            Self::DockerUnreachable { .. } => "DockerUnreachable",
            Self::DockerReachable { .. } => "DockerReachable",
            Self::ContainerInventoryObserved { .. } => "ContainerInventoryObserved",
            Self::ContainerMonitoringChanged { .. } => "ContainerMonitoringChanged",
            Self::ContainerGroupCreated { .. } => "ContainerGroupCreated",
            Self::ContainerGroupRenamed { .. } => "ContainerGroupRenamed",
            Self::ContainerGroupAppearanceChanged { .. } => "ContainerGroupAppearanceChanged",
            Self::ContainerGroupsReordered { .. } => "ContainerGroupsReordered",
            Self::ContainerGroupSelectorsChanged { .. } => "ContainerGroupSelectorsChanged",
            Self::ContainerGroupDeleted { .. } => "ContainerGroupDeleted",
            Self::ContainerActionPerformed { .. } => "ContainerActionPerformed",
        }
    }

    /// The server whose containers (or monitoring) changed; `None` for group events.
    #[must_use]
    pub const fn server_id(&self) -> Option<ServerId> {
        match self {
            Self::ContainerDiscovered { server_id, .. }
            | Self::ContainerRecreated { server_id, .. }
            | Self::ContainerStateChanged { server_id, .. }
            | Self::ContainerHealthChanged { server_id, .. }
            | Self::ContainerRestartLoopDetected { server_id, .. }
            | Self::ContainerVanished { server_id, .. }
            | Self::DockerUnreachable { server_id, .. }
            | Self::DockerReachable { server_id, .. }
            | Self::ContainerInventoryObserved { server_id, .. }
            | Self::ContainerMonitoringChanged { server_id, .. }
            | Self::ContainerActionPerformed { server_id, .. } => Some(*server_id),
            _ => None,
        }
    }

    /// An event of a [`super::ContainerGroup`] (it changes the membership of every
    /// container).
    #[must_use]
    pub const fn is_group_event(&self) -> bool {
        self.server_id().is_none()
    }
}
