//! `ImageNormalizer` with the `image` crate (SDD §6.10.1): decodes an accepted upload (PNG,
//! JPEG, WebP or the first frame of a GIF) with size limits, crops the centred square,
//! resizes it to 256 × 256 and encodes a fresh PNG. Re-encoding drops every metadata block
//! (EXIF, XMP, ICC, text chunks) and neutralises crafted files: only pixels survive.

use std::io::Cursor;

use arka_application::ports::{ImageError, ImageNormalizer, NormalizedImage};
use arka_domain::inventory::{ImageFormat, MAX_SOURCE_SIDE, NORMALIZED_SIZE};
use arka_domain::shared::Sha256;
use async_trait::async_trait;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{ImageEncoder, ImageReader, Limits};
use sha2::Digest;

/// Largest allocation while decoding (a 8192 × 8192 RGBA frame is 256 MiB).
const MAX_DECODE_ALLOC: u64 = 300 * 1024 * 1024;

/// The [`ImageNormalizer`] of the app.
#[derive(Debug, Clone, Copy, Default)]
pub struct PngImageNormalizer;

#[async_trait]
impl ImageNormalizer for PngImageNormalizer {
    async fn normalize(
        &self,
        bytes: Vec<u8>,
        format: ImageFormat,
    ) -> Result<NormalizedImage, ImageError> {
        tokio::task::spawn_blocking(move || normalize(&bytes, format))
            .await
            .map_err(|e| ImageError::Internal(e.to_string()))?
    }
}

const fn codec(format: ImageFormat) -> image::ImageFormat {
    match format {
        ImageFormat::Png => image::ImageFormat::Png,
        ImageFormat::Jpeg => image::ImageFormat::Jpeg,
        ImageFormat::WebP => image::ImageFormat::WebP,
        ImageFormat::Gif => image::ImageFormat::Gif,
    }
}

fn reader(bytes: &[u8], format: ImageFormat) -> ImageReader<Cursor<&[u8]>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), codec(format));
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    reader.limits(limits);
    reader
}

/// Synchronous normalisation (CPU work; run it off the async runtime).
pub fn normalize(bytes: &[u8], format: ImageFormat) -> Result<NormalizedImage, ImageError> {
    // The header first: refuse a decompression bomb before allocating its pixels.
    let (width, height) = ImageReader::with_format(Cursor::new(bytes), codec(format))
        .into_dimensions()
        .map_err(|e| ImageError::Unreadable(e.to_string()))?;
    if width > MAX_SOURCE_SIDE || height > MAX_SOURCE_SIDE {
        return Err(ImageError::TooManyPixels {
            width,
            height,
            max: MAX_SOURCE_SIDE,
        });
    }
    if width == 0 || height == 0 {
        return Err(ImageError::Unreadable("empty image".into()));
    }
    let decoded = reader(bytes, format)
        .decode()
        .map_err(|e| ImageError::Unreadable(e.to_string()))?;
    let side = width.min(height);
    let square = decoded.crop_imm((width - side) / 2, (height - side) / 2, side, side);
    let resized = square
        .resize_exact(NORMALIZED_SIZE, NORMALIZED_SIZE, FilterType::Lanczos3)
        .to_rgba8();
    let mut png = Vec::new();
    PngEncoder::new_with_quality(&mut png, CompressionType::Best, PngFilter::Adaptive)
        .write_image(
            resized.as_raw(),
            NORMALIZED_SIZE,
            NORMALIZED_SIZE,
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| ImageError::Internal(e.to_string()))?;
    let hex: String = sha2::Sha256::digest(&png)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let sha256 = Sha256::new(hex).map_err(|e| ImageError::Internal(e.to_string()))?;
    Ok(NormalizedImage {
        png,
        size: NORMALIZED_SIZE,
        sha256,
    })
}
