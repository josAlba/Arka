//! Persistence of the Storage context (SDD §13): `destinations`, `version_copies` (saved with
//! the versions), the read models `rm_destinations` and `rm_versions.copies_json`, and the
//! activity entries of the destinations.

pub(crate) mod activity;
pub mod catalog_json;
pub(crate) mod model;
pub(crate) mod projector;
mod repos;
mod scanner;
mod stats;
mod transfers;

pub use catalog_json::JsonCatalogSnapshot;
pub use projector::StorageProjector;
pub use repos::SqliteDestinationRepository;
pub use scanner::DestinationsScanner;
pub use stats::{DestinationStatsProjector, SqliteDestinationStats};
pub use transfers::SqliteTransferRepository;
