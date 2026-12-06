//! `UploadImage`: an icon uploaded by the user (SDD §6.10.1). Checks the format (PNG, JPEG,
//! WebP or GIF, never SVG) and the size (≤ 5 MB), normalises it to a square PNG without
//! metadata and stores it deduplicated by SHA-256. Images nobody uses after an hour (an
//! editor that was cancelled) are purged on the next upload.

use std::sync::Arc;

use arka_domain::inventory::ImageFormat;
use arka_domain::shared::ImageId;
use arka_time::SignedDuration;
use async_trait::async_trait;

use crate::bus::{Command, CommandHandler};
use crate::context::AppContext;
use crate::dto::UploadedImageDto;
use crate::error::AppError;
use crate::ports::{Clock, ImageNormalizer, ImageRepository};

/// The raw bytes of the file (the IPC layer decodes them from base64).
#[derive(Clone, PartialEq, Eq)]
pub struct UploadImage {
    pub bytes: Vec<u8>,
}

impl std::fmt::Debug for UploadImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UploadImage")
            .field("bytes", &self.bytes.len())
            .finish()
    }
}

impl Command for UploadImage {
    type Output = UploadedImageDto;
    const NAME: &'static str = "UploadImage";
    /// Decoding is CPU work: it must not hold the single writer of the database.
    const TRANSACTIONAL: bool = false;

    fn validate(&self) -> Result<(), AppError> {
        ImageFormat::sniff(&self.bytes)
            .map(drop)
            .map_err(Into::into)
    }
}

/// How long an unused upload is kept.
const UNUSED_GRACE: SignedDuration = SignedDuration::from_hours(1);

pub struct UploadImageHandler {
    images: Arc<dyn ImageRepository>,
    normalizer: Arc<dyn ImageNormalizer>,
    clock: Arc<dyn Clock>,
}

impl UploadImageHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            images: ctx.images.clone(),
            normalizer: ctx.image_normalizer.clone(),
            clock: ctx.clock.clone(),
        }
    }
}

#[async_trait]
impl CommandHandler<UploadImage> for UploadImageHandler {
    async fn handle(&self, cmd: UploadImage) -> Result<UploadedImageDto, AppError> {
        let format = ImageFormat::sniff(&cmd.bytes)?;
        let image = self.normalizer.normalize(cmd.bytes, format).await?;
        let now = self.clock.now();
        let purged = self.images.purge_unreferenced(now - UNUSED_GRACE).await?;
        if purged > 0 {
            tracing::info!(purged, "unused uploaded images deleted");
        }
        let id = self.images.store(ImageId::new(), &image, now).await?;
        Ok(UploadedImageDto {
            id: id.to_string(),
            size: image.size,
            bytes: u64::try_from(image.png.len()).unwrap_or(u64::MAX),
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::TestEnv;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nfake";

    #[test]
    fn stores_the_normalised_image_once() {
        let env = TestEnv::new();
        let a = block_on(env.commands().dispatch(UploadImage {
            bytes: PNG.to_vec(),
        }))
        .unwrap();
        assert_eq!(a.size, 256);
        let b = block_on(env.commands().dispatch(UploadImage {
            bytes: PNG.to_vec(),
        }))
        .unwrap();
        assert_eq!(a.id, b.id, "deduplicated by SHA-256");
        assert_eq!(env.images.len(), 1);
    }

    #[test]
    fn rejects_svg_and_unknown_files() {
        let env = TestEnv::new();
        let svg = block_on(env.commands().dispatch(UploadImage {
            bytes: b"<svg xmlns='http://www.w3.org/2000/svg'/>".to_vec(),
        }))
        .unwrap_err();
        assert_eq!(svg.message_key(), "errors.validation.unsupportedImage");
        let text = block_on(env.commands().dispatch(UploadImage {
            bytes: b"just text".to_vec(),
        }))
        .unwrap_err();
        assert_eq!(text.code(), "validation");
        assert_eq!(env.images.len(), 0);
    }

    #[test]
    fn unreadable_data_is_a_validation_error() {
        let env = TestEnv::new();
        env.image_normalizer.fail_next();
        let err = block_on(env.commands().dispatch(UploadImage {
            bytes: PNG.to_vec(),
        }))
        .unwrap_err();
        assert_eq!(err.message_key(), "errors.validation.unsupportedImage");
    }

    #[test]
    fn purges_abandoned_uploads() {
        let env = TestEnv::new();
        let old = env.seed_image(b"old");
        env.clock.advance(SignedDuration::from_hours(2));
        block_on(env.commands().dispatch(UploadImage {
            bytes: PNG.to_vec(),
        }))
        .unwrap();
        assert!(!env.images.contains(old));
        assert_eq!(env.images.len(), 1);
    }
}
