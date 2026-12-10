//! `encode`: packed RGB pixels as a JPEG (trickplay sheets, chapter
//! pictures).

use image::ExtendedColorType;
use image::ImageEncoder;
use image::codecs::jpeg::JpegEncoder;

use crate::ImageSize;
use crate::ProcessError;

/// `pixels` (RGB, rows packed, `size`) as a JPEG of `quality` (1 to 100).
///
/// # Errors
/// The pixels do not fill `size`.
pub fn encode(size: ImageSize, pixels: &[u8], quality: u8) -> Result<Vec<u8>, ProcessError> {
    let mut bytes = Vec::new();
    JpegEncoder::new_with_quality(&mut bytes, quality.clamp(1, 100))
        .write_image(pixels, size.width, size.height, ExtendedColorType::Rgb8)
        .map_err(|_| ProcessError::Encode)?;
    Ok(bytes)
}
