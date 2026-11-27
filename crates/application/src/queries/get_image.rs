//! `GetImage`: the bytes of an uploaded icon (SDD §6.10.1). The app serves them through the
//! `arka-image://` URI scheme, so the webview caches them by id (an id never changes its
//! content: images are immutable and deduplicated).

use std::sync::Arc;

use arka_domain::shared::ImageId;
use async_trait::async_trait;

use crate::bus::{Query, QueryHandler};
use crate::context::AppContext;
use crate::error::AppError;
use crate::ports::ImageRepository;
use crate::support::parse_id;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GetImage {
    pub image_id: String,
}

/// A normalised PNG.
#[derive(Clone, PartialEq, Eq)]
pub struct ImageData {
    pub mime: String,
    pub bytes: Vec<u8>,
    /// Content hash, usable as an `ETag`.
    pub sha256: String,
}

impl std::fmt::Debug for ImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ImageData")
            .field("mime", &self.mime)
            .field("bytes", &self.bytes.len())
            .finish_non_exhaustive()
    }
}

impl Query for GetImage {
    type Output = ImageData;
    const NAME: &'static str = "GetImage";

    fn validate(&self) -> Result<(), AppError> {
        parse_id::<ImageId>(&self.image_id).map(drop)
    }
}

pub struct GetImageHandler {
    images: Arc<dyn ImageRepository>,
}

impl GetImageHandler {
    #[must_use]
    pub fn new(ctx: &AppContext) -> Self {
        Self {
            images: ctx.images.clone(),
        }
    }
}

#[async_trait]
impl QueryHandler<GetImage> for GetImageHandler {
    async fn handle(&self, query: GetImage) -> Result<ImageData, AppError> {
        let id: ImageId = parse_id(&query.image_id)?;
        let image = self
            .images
            .get(id)
            .await?
            .ok_or_else(|| AppError::not_found("image", id))?;
        Ok(ImageData {
            mime: image.mime,
            bytes: image.bytes,
            sha256: image.sha256.as_str().to_owned(),
        })
    }
}

#[cfg(test)]
mod tests {
    use futures::executor::block_on;

    use super::*;
    use crate::testing::TestEnv;

    #[test]
    fn returns_the_png_or_not_found() {
        let env = TestEnv::new();
        let id = env.seed_image(b"png-bytes");
        let image = block_on(env.queries().ask(GetImage {
            image_id: id.to_string(),
        }))
        .unwrap();
        assert_eq!(image.mime, "image/png");
        assert_eq!(image.bytes, b"png-bytes");
        let err = block_on(env.queries().ask(GetImage {
            image_id: ImageId::new().to_string(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "not_found");
        let err = block_on(env.queries().ask(GetImage {
            image_id: "nope".into(),
        }))
        .unwrap_err();
        assert_eq!(err.code(), "validation");
    }
}
