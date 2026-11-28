//! Adaptadores: persistencia SQLite, conectores, repositorio local, scheduler y executor.

// 3A · infra-persistence
pub mod events;
pub mod persistence;

// 3B · infra-runtime
pub mod compression;
pub mod connectors;
/// Destinations of the versions (ADR-011): volumes, SFTP, FTP, the registry and the volumes
/// of this computer.
pub mod destinations;
/// 2B-crypt · `age` per destination (SDD §16.1).
pub mod encryption;
pub mod execution;
pub mod images;
pub mod repository;
pub mod scheduling;
pub mod secrets;
pub mod system;

// 2A-index · the index of each version (SDD §12.3)
pub mod version_index;

// 2A-docker · containers (ADR-010)
pub mod containers;

// 2A-ops · notifications, verification, RebuildCatalog and the configuration XML
pub mod config_xml;
pub mod ops;

// G-data · the data explorer of a dump (SDD §14.13)
pub mod explorer;
// G-files · the server file explorer (SDD §14.12): transfer queue and local inspection.
pub mod files;

// G-term · terminals on the servers and on this computer (SDD §14.11)
pub mod terminal;

// G-git · the Git repositories of the servers (SDD §6.14)
pub mod source_control;

// G-alerts · the space watch (SDD §10.9) and the notification centre (SDD §10.10).
pub mod alerts;
pub mod space;
/// Persistence of the destinations and the copies (wave 2B).
pub mod storage;

// 4-ops · scripts, run conditions, report and e-mail, calendar, ~/.ssh/config and VSS.
pub mod daily;
