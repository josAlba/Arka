//! The notification centre (SDD §10.10): its SQLite storage (`alerts`) and the read model
//! of the list and the bell (`rm_alerts`).

pub(crate) mod model;
mod projector;
mod repos;

pub use projector::AlertsProjector;
pub use repos::{SqliteAlertReader, SqliteAlertRepository};
