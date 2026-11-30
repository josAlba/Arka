//! Commands of the bandwidth limits (SDD §10.17).

mod set_destination_bandwidth;
mod set_global_bandwidth;
mod set_server_bandwidth;

pub use set_destination_bandwidth::{SetDestinationBandwidth, SetDestinationBandwidthHandler};
pub use set_global_bandwidth::{SetGlobalBandwidth, SetGlobalBandwidthHandler};
pub use set_server_bandwidth::{SetServerBandwidth, SetServerBandwidthHandler};
