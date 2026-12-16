//! `LibjxlEncoder`: JPEG XL through libjxl (`jpegxl-rs`, vendored).

use jpegxl_rs::encode::EncoderFrame;

use crate::jxl_encoder::JxlEncoder;
use crate::jxl_encoder::JxlError;
use crate::jxl_encoder::JxlPixels;

/// The libjxl backend.
#[derive(Debug, Clone, Copy)]
pub struct LibjxlEncoder;

impl JxlEncoder for LibjxlEncoder {
    fn encode_pixels(&self, pixels: JxlPixels<'_>, quality: u8) -> Result<Vec<u8>, JxlError> {
        let mut encoder = jpegxl_rs::encoder_builder()
            .has_alpha(pixels.has_alpha)
            .quality(crate::jxl_encoder::distance_from_quality(quality))
            .build()
            .map_err(|_| JxlError)?;
        let channels = if pixels.has_alpha { 4 } else { 3 };
        let frame = EncoderFrame::new(pixels.data).num_channels(channels);
        encoder
            .encode_frame(&frame, pixels.width, pixels.height)
            .map_err(|_| JxlError)
    }

    fn recompress_jpeg(&self, jpeg: &[u8]) -> Result<Vec<u8>, JxlError> {
        let mut encoder = jpegxl_rs::encoder_builder()
            .use_container(true)
            .uses_original_profile(true)
            .build()
            .map_err(|_| JxlError)?;
        encoder.encode_jpeg(jpeg).map_err(|_| JxlError)
    }
}
