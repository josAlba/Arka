//! Storage context (SDD §6.11, ADR-011): the destinations where versions are kept.

mod destination;
mod events;
mod kind;
mod values;

pub use destination::{Destination, DestinationParts, THIS_MAC_DESTINATION};
pub use events::StorageEvent;
pub use kind::{DestinationFamily, DestinationKind, DestinationLocation};
pub use values::{
    AgeRecipient, DestinationEncryption, DestinationName, DestinationStatus, FileSystemKind, KeyId,
    RelativePath, ShareUrl, VolumeUuid,
};
