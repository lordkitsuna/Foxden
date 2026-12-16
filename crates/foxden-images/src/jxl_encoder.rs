//! `JxlEncoder`: JPEG XL output (ADR 0008), from one of two build-time
//! backends: libjxl (`jxl-libjxl`) or the pure-Rust `jxl-encoder`
//! (`jxl-rust`), or none.

use thiserror::Error;

#[cfg(all(feature = "jxl-libjxl", feature = "jxl-rust"))]
compile_error!("enable at most one JPEG XL backend: `jxl-libjxl` or `jxl-rust`");

/// The JPEG XL backend could not encode.
#[derive(Debug, Error)]
#[error("cannot encode JPEG XL")]
pub struct JxlError;

/// Pixels to encode: RGB or RGBA rows without padding.
#[derive(Debug, Clone, Copy)]
pub struct JxlPixels<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub has_alpha: bool,
}

/// A JPEG XL encoder.
pub trait JxlEncoder: Sync {
    /// Encodes pixels at a JPEG-style `quality` (0 to 100; 100 is
    /// lossless).
    ///
    /// # Errors
    /// The backend fails.
    fn encode_pixels(&self, pixels: JxlPixels<'_>, quality: u8) -> Result<Vec<u8>, JxlError>;

    /// Recompresses a JPEG file losslessly; the original JPEG can be
    /// rebuilt from the result bit for bit.
    ///
    /// # Errors
    /// The JPEG uses something the backend cannot carry over.
    fn recompress_jpeg(&self, jpeg: &[u8]) -> Result<Vec<u8>, JxlError>;
}

/// What the About page says of a JPEG XL backend (ADR 0008).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JxlBackend {
    pub name: &'static str,
    /// Its licence, as an SPDX expression.
    pub licence: &'static str,
    /// Its source.
    pub homepage: &'static str,
    /// Whether the licence's network clause (AGPL) asks the server to
    /// offer its users the source.
    pub network_clause: bool,
}

/// The backend this build has, described, if any.
#[must_use]
pub fn jxl_backend() -> Option<JxlBackend> {
    #[cfg(feature = "jxl-libjxl")]
    return Some(JxlBackend {
        name: "libjxl (jpegxl-rs)",
        licence: "BSD-3-Clause",
        homepage: "https://github.com/libjxl/libjxl",
        network_clause: false,
    });
    #[cfg(feature = "jxl-rust")]
    return Some(JxlBackend {
        name: "jxl-encoder",
        licence: "AGPL-3.0-only",
        homepage: "https://crates.io/crates/jxl-encoder",
        network_clause: true,
    });
    #[cfg(not(any(feature = "jxl-libjxl", feature = "jxl-rust")))]
    None
}

/// The backend this build has, if any.
#[must_use]
pub fn jxl_encoder() -> Option<&'static dyn JxlEncoder> {
    #[cfg(feature = "jxl-libjxl")]
    return Some(&crate::libjxl_encoder::LibjxlEncoder);
    #[cfg(feature = "jxl-rust")]
    return Some(&crate::rust_jxl_encoder::RustJxlEncoder);
    #[cfg(not(any(feature = "jxl-libjxl", feature = "jxl-rust")))]
    None
}

/// libjxl's `JxlEncoderDistanceFromQuality`: the butteraugli distance for
/// a JPEG-style quality (0 is lossless).
#[must_use]
pub fn distance_from_quality(quality: u8) -> f32 {
    let quality = f32::from(quality);
    if quality >= 100.0 {
        0.0
    } else if quality >= 30.0 {
        0.1 + (100.0 - quality) * 0.09
    } else {
        53.0 / 3000.0 * quality * quality - 23.0 / 20.0 * quality + 25.0
    }
}

#[cfg(test)]
mod tests {

    #[test]
    fn distances_follow_libjxl() {
        assert!(super::distance_from_quality(100) == 0.0);
        assert!((super::distance_from_quality(90) - 1.0).abs() < 1e-6);
        assert!((super::distance_from_quality(30) - 6.4).abs() < 1e-5);
        assert!((super::distance_from_quality(10) - 15.266_667).abs() < 1e-4);
        assert!((super::distance_from_quality(0) - 25.0).abs() < 1e-6);
    }
}
