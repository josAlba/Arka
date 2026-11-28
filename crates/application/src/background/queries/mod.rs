//! Queries of Arka in the background (SDD §14.15). They only read.

mod get_tray_status;

pub use get_tray_status::{GetTrayStatus, GetTrayStatusHandler};
