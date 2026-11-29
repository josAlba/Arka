//! Shared kernel: identifiers, common value objects, errors and domain events.

mod appearance;
mod byte_size;
mod error;
mod events;
mod identity;
mod ids;
mod sha256;
mod slug;
pub(crate) mod text;

pub use appearance::{Appearance, ICON_KEYS, IconKey, IconRef};
pub use byte_size::ByteSize;
pub use error::DomainError;
pub use events::DomainEvent;
pub use identity::{
    ACCENT_HUE, ALLOWED_HUE_MAX, ALLOWED_HUE_MIN, Hue, HueShift, IdentityColor, PaletteColor,
    is_reserved,
};
pub use ids::DrillId;
pub use ids::{
    AlertId, DestinationId, GitRepoId, ImageId, PlanId, RestoreId, RestoreItemId, RunId,
    ServerGroupId, ServerId, TransferId, VersionId,
};
pub use sha256::Sha256;
pub use slug::Slug;
