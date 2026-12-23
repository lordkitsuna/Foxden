//! `encode_webp`: lossy WebP through libwebp's simple encoding API (the
//! `image` crate writes lossless WebP only; ADR 0077).
#![expect(unsafe_code, reason = "libwebp is a C library")]

use std::ffi::c_int;

use thiserror::Error;

/// libwebp could not encode the image.
#[derive(Debug, Error)]
#[error("cannot encode WebP")]
pub struct WebpError;

/// Pixels to encode: RGB or RGBA rows without padding.
#[derive(Debug, Clone, Copy)]
pub enum WebpPixels<'a> {
    Rgb(&'a [u8]),
    Rgba(&'a [u8]),
}

/// Encodes `width` x `height` pixels at `quality` (0 to 100).
///
/// # Errors
/// The size is beyond WebP's 16383 pixels, the buffer is too short, or
/// libwebp fails.
pub fn encode_webp(
    pixels: WebpPixels<'_>,
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Vec<u8>, WebpError> {
    let limit = libwebp_sys::WEBP_MAX_DIMENSION;
    if width == 0 || height == 0 || width > limit || height > limit {
        return Err(WebpError);
    }
    let (data, channels) = match pixels {
        WebpPixels::Rgb(data) => (data, 3),
        WebpPixels::Rgba(data) => (data, 4),
    };
    let stride = width as usize * channels;
    if data.len() < stride * height as usize {
        return Err(WebpError);
    }
    let width = c_int::try_from(width).map_err(|_| WebpError)?;
    let height = c_int::try_from(height).map_err(|_| WebpError)?;
    let stride = c_int::try_from(stride).map_err(|_| WebpError)?;
    let mut output: *mut u8 = std::ptr::null_mut();
    let quality = f32::from(quality.min(100));
    let size = match pixels {
        // SAFETY: `data` holds `height` rows of `stride` bytes (checked
        // above) and stays borrowed for the call; `output` is a valid
        // place for libwebp to store its allocation.
        WebpPixels::Rgb(_) => unsafe {
            libwebp_sys::WebPEncodeRGB(
                data.as_ptr(),
                width,
                height,
                stride,
                quality,
                &raw mut output,
            )
        },
        // SAFETY: as above, with four bytes a pixel.
        WebpPixels::Rgba(_) => unsafe {
            libwebp_sys::WebPEncodeRGBA(
                data.as_ptr(),
                width,
                height,
                stride,
                quality,
                &raw mut output,
            )
        },
    };
    if output.is_null() {
        return Err(WebpError);
    }
    let encoded = if size == 0 {
        None
    } else {
        // SAFETY: libwebp returned `size` bytes at `output`, valid until
        // freed below.
        Some(unsafe { std::slice::from_raw_parts(output, size) }.to_vec())
    };
    // SAFETY: `output` was allocated by libwebp and is freed once.
    unsafe { libwebp_sys::WebPFree(output.cast()) };
    encoded.ok_or(WebpError)
}

#[cfg(test)]
mod tests {
    use super::WebpPixels;

    #[test]
    fn encodes_a_lossy_webp() {
        let rgb = vec![200; 16 * 8 * 3];
        let webp = super::encode_webp(WebpPixels::Rgb(&rgb), 16, 8, 80).expect("encodes");
        assert!(webp.starts_with(b"RIFF") && &webp[8..12] == b"WEBP");
        assert_eq!(&webp[12..16], b"VP8 ", "lossy");
        let rgba = vec![100; 4 * 4 * 4];
        let webp = super::encode_webp(WebpPixels::Rgba(&rgba), 4, 4, 80).expect("encodes");
        let decoded = image::load_from_memory(&webp).expect("decodes");
        assert_eq!((decoded.width(), decoded.height()), (4, 4));
    }

    #[test]
    fn bad_sizes_fail() {
        assert!(
            super::encode_webp(WebpPixels::Rgb(&[0; 3]), 2, 2, 80).is_err(),
            "short"
        );
        assert!(
            super::encode_webp(WebpPixels::Rgb(&[]), 0, 0, 80).is_err(),
            "empty"
        );
        let wide = vec![0; 20_000 * 3];
        assert!(super::encode_webp(WebpPixels::Rgb(&wide), 20_000, 1, 80).is_err());
    }
}
