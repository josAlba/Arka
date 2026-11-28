//! Uploaded images (SDD §6.10.1): the rules an upload must meet before it is decoded.
//!
//! The infrastructure decodes the accepted formats and re-encodes them as a square PNG of
//! [`NORMALIZED_SIZE`] (centred crop, no metadata), which neutralises malicious files. SVG is
//! never accepted: it can carry scripts.

use crate::shared::DomainError;

/// Largest upload accepted (5 MiB).
pub const MAX_UPLOAD_BYTES: usize = 5 * 1024 * 1024;
/// Side of the normalised PNG, in pixels.
pub const NORMALIZED_SIZE: u32 = 256;
/// Largest side of a source image (decompression bombs are rejected before decoding).
pub const MAX_SOURCE_SIDE: u32 = 8192;

/// Formats accepted for an upload, recognised by their signature (never by a file name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    WebP,
    /// Only the first frame is kept: the icon is static.
    Gif,
}

impl ImageFormat {
    /// Checks the size and recognises the format of an upload. Fails for empty or too big
    /// files, SVG and anything that is not PNG, JPEG, WebP or GIF.
    pub fn sniff(bytes: &[u8]) -> Result<Self, DomainError> {
        if bytes.is_empty() {
            return Err(DomainError::invalid("image", "the file is empty"));
        }
        if bytes.len() > MAX_UPLOAD_BYTES {
            return Err(DomainError::ImageTooLarge {
                bytes: bytes.len(),
                max: MAX_UPLOAD_BYTES,
            });
        }
        if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Ok(Self::Png);
        }
        if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
            return Ok(Self::Jpeg);
        }
        if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            return Ok(Self::WebP);
        }
        if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
            return Ok(Self::Gif);
        }
        if looks_like_svg(bytes) {
            return Err(DomainError::UnsupportedImage("svg"));
        }
        Err(DomainError::UnsupportedImage("unknown"))
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Png => "png",
            Self::Jpeg => "jpeg",
            Self::WebP => "webp",
            Self::Gif => "gif",
        }
    }
}

/// XML / SVG text (possibly after a BOM and whitespace).
fn looks_like_svg(bytes: &[u8]) -> bool {
    let head = &bytes[..bytes.len().min(1024)];
    let text = String::from_utf8_lossy(head).to_ascii_lowercase();
    let text = text.trim_start_matches('\u{feff}').trim_start();
    text.starts_with("<?xml") || text.starts_with("<svg") || text.contains("<svg")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_the_accepted_formats() {
        assert_eq!(
            ImageFormat::sniff(b"\x89PNG\r\n\x1a\n....").unwrap(),
            ImageFormat::Png
        );
        assert_eq!(
            ImageFormat::sniff(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 0]).unwrap(),
            ImageFormat::Jpeg
        );
        assert_eq!(
            ImageFormat::sniff(b"RIFF\x10\0\0\0WEBPVP8 ").unwrap(),
            ImageFormat::WebP
        );
        assert_eq!(ImageFormat::sniff(b"GIF89a....").unwrap(), ImageFormat::Gif);
    }

    #[test]
    fn rejects_svg_text_and_empty_files() {
        let svg = b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"><script>alert(1)</script></svg>";
        assert_eq!(
            ImageFormat::sniff(svg).unwrap_err(),
            DomainError::UnsupportedImage("svg")
        );
        assert_eq!(
            ImageFormat::sniff(b"  <svg/>").unwrap_err(),
            DomainError::UnsupportedImage("svg")
        );
        assert_eq!(
            ImageFormat::sniff(b"hello, world").unwrap_err(),
            DomainError::UnsupportedImage("unknown")
        );
        assert!(ImageFormat::sniff(b"").is_err());
    }

    #[test]
    fn rejects_files_over_5_mib() {
        let mut big = b"\x89PNG\r\n\x1a\n".to_vec();
        big.resize(MAX_UPLOAD_BYTES + 1, 0);
        assert!(matches!(
            ImageFormat::sniff(&big).unwrap_err(),
            DomainError::ImageTooLarge { .. }
        ));
        big.truncate(MAX_UPLOAD_BYTES);
        assert!(ImageFormat::sniff(&big).is_ok());
    }
}
