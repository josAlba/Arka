//! Storage context (SDD §6.11, ADR-011): the destinations where versions are kept.

mod cloud;
mod destination;
mod events;
mod kind;
mod password;
mod quota;
mod speed;
mod transfer;
mod values;

pub use cloud::{AccessKeyId, BucketName, HttpsUrl, S3Provider, S3Region, is_loopback};
pub use destination::{Destination, DestinationParts, THIS_MAC_DESTINATION};
pub use events::StorageEvent;
pub use kind::{DestinationFamily, DestinationKind, DestinationLocation};
pub use password::{MIN_PASSWORD_CHARS, MIN_PASSWORD_STRENGTH, check_password, password_strength};
pub use quota::{DestinationQuota, QuotaPolicy};
pub use speed::{
    AVAILABILITY_DAYS, Candidate, MIN_PRIMARY_AVAILABILITY, MIN_SAMPLE_BYTES, PrimaryWarning,
    Recommendation, SAMPLE_WINDOW, SpeedDirection, SpeedOrigin, SpeedSample, SpeedSummary,
    SpeedTier, availability, estimate_secs, median, primary_warning, recommend, score, summarize,
};
pub use transfer::{
    DestinationTransfer, TransferMode, TransferParts, TransferProgress, TransferScope,
    TransferState,
};
pub use values::{
    AgeRecipient, DestinationEncryption, DestinationName, DestinationStatus, FileSystemKind, KeyId,
    RelativePath, ShareUrl, VolumeUuid,
};
