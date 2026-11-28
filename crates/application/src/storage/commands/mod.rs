//! Commands of the Storage context (SDD §9.2).

pub mod add_destination;
pub mod cancel_destination_transfer;
pub mod change_plan_targets;
pub mod deliver_pending_copies;
pub mod eject_destination;
pub mod eject_volume;
pub mod move_destination_root;
pub mod observe_destination;
pub mod remove_destination;
pub mod resume_destination_transfer;
pub mod set_destination_quota;
pub mod test_destination;
pub mod transfer_destination;
pub mod trust_destination_host_key;
pub mod update_destination;

pub use add_destination::{AddDestination, AddDestinationHandler};
pub use cancel_destination_transfer::{
    CancelDestinationTransfer, CancelDestinationTransferHandler,
};
pub use change_plan_targets::{ChangePlanTargets, ChangePlanTargetsHandler};
pub use deliver_pending_copies::{DeliverPendingCopies, DeliverPendingCopiesHandler};
pub use eject_destination::{EjectDestination, EjectDestinationHandler};
pub use eject_volume::{EjectVolume, EjectVolumeHandler};
pub use move_destination_root::{MoveDestinationRoot, MoveDestinationRootHandler};
pub use observe_destination::{
    DestinationObservation, ObserveDestination, ObserveDestinationHandler,
};
pub use remove_destination::{RemoveDestination, RemoveDestinationHandler};
pub use resume_destination_transfer::{
    ResumeDestinationTransfer, ResumeDestinationTransferHandler,
};
pub use set_destination_quota::{SetDestinationQuota, SetDestinationQuotaHandler};
pub use test_destination::{DestinationDraftInput, TestDestination, TestDestinationHandler};
pub use transfer_destination::{TransferDestination, TransferDestinationHandler};
pub use trust_destination_host_key::{TrustDestinationHostKey, TrustDestinationHostKeyHandler};
pub use update_destination::{UpdateDestination, UpdateDestinationHandler};
