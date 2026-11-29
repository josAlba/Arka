//! Arka domain: aggregates, value objects, domain events and pure services. No I/O.
//!
//! Bounded contexts (SDD §6.1):
//! - [`inventory`]: `Server` and its accesses.
//! - [`tasks`]: `BackupPlan` (a backup task), schedule and retention policy.
//! - [`execution`]: `BackupRun` and its state machine.
//! - [`catalog`]: `BackupVersion` (the registry of copies).
//! - [`restore`]: `RestoreJob` (restoring versions) and the `PointInTimeResolver`.
//! - [`containers`]: `ContainerInventory` and `ContainerGroup` (Docker, read-only).
//! - [`ops`]: the space watch and the alerts of the notification centre (SDD §10.9, §10.10).
//! - [`storage`]: `Destination` (where versions are kept, SDD §6.11).
//! - [`source_control`]: `GitRepository` (the Git repositories of the servers, SDD §6.14).
//! - [`drill`]: `RestoreDrill` (restore drills of the versions, SDD §10.11).
//! - [`services`]: pure domain services (retention, next fire, version naming).
//!
//! The domain never reads the clock: every mutation receives `now` explicitly.

pub mod catalog;
pub mod containers;
pub mod drill;
pub mod execution;
pub mod inventory;
pub mod ops;
pub mod restore;
pub mod services;
pub mod shared;
pub mod source_control;
pub mod storage;
pub mod tasks;

pub use shared::{DomainError, DomainEvent};
