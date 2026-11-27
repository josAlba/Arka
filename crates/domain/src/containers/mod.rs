//! Containers context (SDD §6.8, §6.9, ADR-010): what Arka knows of the Docker containers of
//! each server ([`ContainerInventory`]) and how the user groups them ([`ContainerGroup`]).
//!
//! Arka only **observes**: nothing here acts on a container. The metrics (CPU, memory,
//! network, I/O) are ephemeral telemetry and never enter the domain.

mod events;
mod group;
mod inventory;
mod resolver;
mod state;
mod values;

pub use events::ContainerEvent;
pub use group::{
    ContainerFacts, ContainerGroup, ContainerGroupParts, MembershipSelector,
    compact_container_groups, reorder_container_groups,
};
pub use inventory::{
    ContainerInventory, ContainerInventoryParts, ContainerObservation, InventorySnapshot,
    ObservedContainer, REPORT_EVERY, RESTART_LOOP_THRESHOLD, RESTART_LOOP_WINDOW, RestartHistory,
};
pub use resolver::{GroupMembershipResolver, Membership, MembershipReason, Shadowing};
pub use state::{
    ContainerHealth, ContainerState, ContainerStatus, DockerReachability, UnreachableKind,
    UnreachableReason,
};
pub use values::{
    ComposeProject, ComposeService, ContainerGroupId, ContainerGroupName, ContainerId,
    ContainerName, ImageRef, NamePattern, PortProtocol, PublishedPort,
};
