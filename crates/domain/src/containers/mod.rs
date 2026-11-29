//! Containers context (SDD §6.8, §6.9, ADR-010): what Arka knows of the Docker containers of
//! each server ([`ContainerInventory`]) and how the user groups them ([`ContainerGroup`]).
//!
//! The monitor only **observes**. Acting on a container (restart, stop, start, logs) is an
//! explicit, confirmed user command ([`ContainerAction`], phase 3). The metrics (CPU, memory,
//! network, I/O) are telemetry and never enter the domain (only their aggregated history is
//! stored, outside it).

mod action;
mod events;
mod group;
mod inventory;
mod resolver;
mod state;
mod values;

pub use action::{ActionOutcome, ContainerAction};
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
    ContainerName, DockerVolumeName, ImageRef, NamePattern, PortProtocol, PublishedPort,
};
