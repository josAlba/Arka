//! Commands of the Storage context (SDD §9.2).

pub mod add_destination;
pub mod cancel_destination_transfer;
pub mod change_destination_password;
pub mod change_plan_targets;
pub mod check_repositories;
pub mod compact_repository;
pub mod deliver_pending_copies;
pub mod disable_destination_encryption;
pub mod eject_destination;
pub mod eject_volume;
pub mod enable_destination_encryption;
pub mod export_version_as_zip;
pub mod move_destination_root;
pub mod observe_destination;
pub mod open_recovery_source;
pub mod remove_destination;
pub mod repair_repository;
pub mod repair_version;
pub mod resume_destination_transfer;
pub mod rotate_destination_key;
pub mod set_destination_quota;
pub mod test_destination;
pub mod transfer_destination;
pub mod trust_destination_host_key;
pub mod unlock_destination;
pub mod update_destination;

pub use add_destination::{AddDestination, AddDestinationHandler};
pub use cancel_destination_transfer::{
    CancelDestinationTransfer, CancelDestinationTransferHandler,
};
pub use change_destination_password::{
    ChangeDestinationPassword, ChangeDestinationPasswordHandler,
};
pub use change_plan_targets::{ChangePlanTargets, ChangePlanTargetsHandler};
pub use check_repositories::{CheckRepositories, CheckRepositoriesHandler, RepositoriesCheckDto};
pub use compact_repository::{CompactRepository, CompactRepositoryHandler};
pub use deliver_pending_copies::{DeliverPendingCopies, DeliverPendingCopiesHandler};
pub use disable_destination_encryption::{
    DisableDestinationEncryption, DisableDestinationEncryptionHandler,
};
pub use eject_destination::{EjectDestination, EjectDestinationHandler};
pub use eject_volume::{EjectVolume, EjectVolumeHandler};
pub use enable_destination_encryption::{
    EnableDestinationEncryption, EnableDestinationEncryptionHandler,
};
pub use export_version_as_zip::{
    ExportVersionAsZip, ExportVersionAsZipHandler, ExportedZipDto, export_file_name,
};
pub use move_destination_root::{MoveDestinationRoot, MoveDestinationRootHandler};
pub use observe_destination::{
    DestinationObservation, ObserveDestination, ObserveDestinationHandler,
};
pub use open_recovery_source::{OpenRecoverySource, OpenRecoverySourceHandler};
pub use remove_destination::{RemoveDestination, RemoveDestinationHandler};
pub use repair_repository::{RepairOutcomeDto, RepairRepository, RepairRepositoryHandler};
pub use repair_version::{RepairVersion, RepairVersionHandler, VersionRepairDto};
pub use resume_destination_transfer::{
    ResumeDestinationTransfer, ResumeDestinationTransferHandler,
};
pub use rotate_destination_key::{RotateDestinationKey, RotateDestinationKeyHandler};
pub use set_destination_quota::{SetDestinationQuota, SetDestinationQuotaHandler};
pub use test_destination::{DestinationDraftInput, TestDestination, TestDestinationHandler};
pub use transfer_destination::{TransferDestination, TransferDestinationHandler};
pub use trust_destination_host_key::{TrustDestinationHostKey, TrustDestinationHostKeyHandler};
pub use unlock_destination::{
    LockDestination, LockDestinationHandler, UnlockDestination, UnlockDestinationHandler,
};
pub use update_destination::{UpdateDestination, UpdateDestinationHandler};
