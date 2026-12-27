//! `RustJxlEncoder`: JPEG XL through the pure-Rust `jxl-encoder`
//! (AGPL-3.0; ADR 0008).

use jxl_encoder::LosslessConfig;
use jxl_encoder::LossyConfig;
use jxl_encoder::PixelLayout;

use crate::jxl_encoder::JxlEncoder;
use crate::jxl_encoder::JxlError;
use crate::jxl_encoder::JxlPixels;

/// The `jxl-encoder` backend.
#[derive(Debug, Clone, Copy)]
pub struct RustJxlEncoder;

impl JxlEncoder for RustJxlEncoder {
    fn encode_pixels(&self, pixels: JxlPixels<'_>, quality: u8) -> Result<Vec<u8>, JxlError> {
        let layout = if pixels.has_alpha {
            PixelLayout::Rgba8
        } else {
            PixelLayout::Rgb8
        };
        let distance = crate::jxl_encoder::distance_from_quality(quality);
        let encoded = if distance == 0.0 {
            LosslessConfig::new().encode(pixels.data, pixels.width, pixels.height, layout)
        } else {
            LossyConfig::new(distance).encode(pixels.data, pixels.width, pixels.height, layout)
        };
        encoded.map_err(|_| JxlError)
    }

    fn recompress_jpeg(&self, jpeg: &[u8]) -> Result<Vec<u8>, JxlError> {
        let parsed = jxl_encoder::jpeg::read_jpeg(jpeg, None, None).map_err(|_| JxlError)?;
        jxl_encoder::jpeg::encode_jpeg_to_jxl_container(&parsed).map_err(|_| JxlError)
    }
}
