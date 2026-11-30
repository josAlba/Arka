//! Adaptadores: persistencia SQLite, conectores, repositorio local, scheduler y executor.

// Persistence and events.
pub mod events;
pub mod persistence;

// Runtime, connectors and destinations.
pub mod bandwidth;
pub mod compression;
pub mod connectors;
/// Destinations of the versions (ADR-011): volumes, SFTP, FTP, the registry and the volumes
/// of this computer.
pub mod dedup;
pub mod destinations;
/// `age` per destination (SDD §16.1).
pub mod encryption;
pub mod execution;
pub mod images;
pub mod repository;
pub mod scheduling;
pub mod secrets;
pub mod system;

// The index of each version (SDD §12.3)
pub mod version_index;

// Containers (ADR-010)
pub mod containers;

// Notifications, verification, RebuildCatalog and the configuration XML
pub mod config_xml;
pub mod ops;

// The data explorer of a dump (SDD §14.13)
pub mod explorer;
// The server file explorer (SDD §14.12): transfer queue and local inspection.
pub mod files;

// Terminals on the servers and on this computer (SDD §14.11)
pub mod terminal;

// The Git repositories of the servers (SDD §6.14)
pub mod source_control;

// The space watch (SDD §10.9) and the notification centre (SDD §10.10).
pub mod alerts;
pub mod space;
/// Persistence of the destinations and the copies (SDD §6.11).
pub mod storage;

// Scripts, run conditions, report and e-mail, calendar, ~/.ssh/config and VSS.
pub mod daily;

// restore drills (SDD §10.11).
pub mod drill;
// the read models of the charts (SDD §9.3): `rm_plan_stats`, `rm_storage_history`.
pub mod stats;
