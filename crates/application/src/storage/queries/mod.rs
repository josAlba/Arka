//! Queries of the Storage context (SDD §9.3). They never write.

pub mod browse_destination;
pub mod detect_volumes;
pub mod get_destination_detail;
pub mod list_destinations;
pub mod locate_volume;

pub use browse_destination::{BrowseDestination, BrowseDestinationHandler};
pub use detect_volumes::{DetectVolumes, DetectVolumesHandler};
pub use get_destination_detail::{GetDestinationDetail, GetDestinationDetailHandler};
pub use list_destinations::{ListDestinations, ListDestinationsHandler, line_state, list};
pub use locate_volume::{LocateVolume, LocateVolumeHandler};
