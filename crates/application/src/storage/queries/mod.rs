//! Queries of the Storage context (SDD §9.3). They never write.

pub mod browse_destination;
pub mod detect_recovery_sources;
pub mod detect_volumes;
pub mod get_dedup_repository;
pub mod get_destination_advice;
pub mod get_destination_detail;
pub mod get_destination_transfer;
pub mod get_recovery_snapshot;
pub mod list_destinations;
pub mod locate_volume;
pub mod prepare_destination_encryption;
pub mod preview_destination_quota;
pub mod preview_destination_transfer;

pub use browse_destination::{BrowseDestination, BrowseDestinationHandler};
pub use detect_recovery_sources::{DetectRecoverySources, DetectRecoverySourcesHandler};
pub use detect_volumes::{DetectVolumes, DetectVolumesHandler};
pub use get_dedup_repository::{GetDedupRepository, GetDedupRepositoryHandler};
pub use get_destination_advice::{GetDestinationAdvice, GetDestinationAdviceHandler};
pub use get_destination_detail::{GetDestinationDetail, GetDestinationDetailHandler};
pub use get_destination_transfer::{
    GetDestinationTransfer, GetDestinationTransferHandler, ListDestinationTransfers,
    ListDestinationTransfersHandler,
};
pub use get_recovery_snapshot::{GetRecoverySnapshot, GetRecoverySnapshotHandler};
pub use list_destinations::{ListDestinations, ListDestinationsHandler, line_state, list};
pub use locate_volume::{LocateVolume, LocateVolumeHandler};
pub use prepare_destination_encryption::{
    PrepareDestinationEncryption, PrepareDestinationEncryptionHandler,
};
pub use preview_destination_quota::{PreviewDestinationQuota, PreviewDestinationQuotaHandler};
pub use preview_destination_transfer::{
    PreviewDestinationTransfer, PreviewDestinationTransferHandler,
};
