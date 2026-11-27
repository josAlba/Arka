//! Uploaded images (SDD §6.10.1): normalisation (decode → square PNG) and storage.

use arka_domain::inventory::ImageFormat;
use arka_domain::shared::{ImageId, Sha256};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use thiserror::Error;

use super::RepoError;

/// A square PNG without metadata, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NormalizedImage {
    pub png: Vec<u8>,
    /// Side in pixels (`NORMALIZED_SIZE`).
    pub size: u32,
    pub sha256: Sha256,
}

/// A stored image.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredImage {
    pub id: ImageId,
    pub sha256: Sha256,
    /// Always `image/png`.
    pub mime: String,
    pub size: u32,
    pub bytes: Vec<u8>,
    pub created_at: DateTime<Utc>,
}

/// Why an accepted upload could not be normalised.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ImageError {
    /// The signature matched but the data does not decode (truncated, corrupt or hostile).
    #[error("the image cannot be read: {0}")]
    Unreadable(String),
    /// A side is bigger than `MAX_SOURCE_SIDE` (decompression bomb guard).
    #[error("the image is {width}×{height} px; the maximum side is {max} px")]
    TooManyPixels { width: u32, height: u32, max: u32 },
    #[error("{0}")]
    Internal(String),
}

/// Decodes an upload and re-encodes it as a square PNG (centred crop, no metadata). CPU work:
/// implementations run it off the async runtime.
#[async_trait]
pub trait ImageNormalizer: Send + Sync {
    async fn normalize(
        &self,
        bytes: Vec<u8>,
        format: ImageFormat,
    ) -> Result<NormalizedImage, ImageError>;
}

/// The `images` table.
#[async_trait]
pub trait ImageRepository: Send + Sync {
    /// Stores the image with `id`, or returns the id of the identical one already stored
    /// (same SHA-256: deduplicated).
    async fn store(
        &self,
        id: ImageId,
        image: &NormalizedImage,
        now: DateTime<Utc>,
    ) -> Result<ImageId, RepoError>;

    async fn get(&self, id: ImageId) -> Result<Option<StoredImage>, RepoError>;

    async fn exists(&self, id: ImageId) -> Result<bool, RepoError>;

    /// Deletes the image if no server or group uses it any more. `true` if deleted.
    async fn delete_if_unreferenced(&self, id: ImageId) -> Result<bool, RepoError>;

    /// Deletes the images nobody uses that were uploaded before `before` (an upload whose
    /// editor was cancelled). Returns how many.
    async fn purge_unreferenced(&self, before: DateTime<Utc>) -> Result<u64, RepoError>;
}
