//! Commands of the Storage context (SDD §9.2).

pub mod add_destination;
pub mod change_plan_targets;
pub mod deliver_pending_copies;
pub mod eject_destination;
pub mod eject_volume;
pub mod move_destination_root;
pub mod observe_destination;
pub mod remove_destination;
pub mod test_destination;
pub mod trust_destination_host_key;
pub mod update_destination;

pub use add_destination::{AddDestination, AddDestinationHandler};
pub use change_plan_targets::{ChangePlanTargets, ChangePlanTargetsHandler};
pub use deliver_pending_copies::{DeliverPendingCopies, DeliverPendingCopiesHandler};
pub use eject_destination::{EjectDestination, EjectDestinationHandler};
pub use eject_volume::{EjectVolume, EjectVolumeHandler};
pub use move_destination_root::{MoveDestinationRoot, MoveDestinationRootHandler};
pub use observe_destination::{
    DestinationObservation, ObserveDestination, ObserveDestinationHandler,
};
pub use remove_destination::{RemoveDestination, RemoveDestinationHandler};
pub use test_destination::{DestinationDraftInput, TestDestination, TestDestinationHandler};
pub use trust_destination_host_key::{TrustDestinationHostKey, TrustDestinationHostKeyHandler};
pub use update_destination::{UpdateDestination, UpdateDestinationHandler};
