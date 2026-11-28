//! `picture_size`: an embedded picture's size as the image decoder sets
//! it (`ff_mjpeg_decode_sof`, PNG's `IHDR` once image data follows), for
//! attached pictures whose container gives none or another one.

use crate::CodecName;
use crate::codec_names;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];

/// The size the decoder for `codec` reads from `data`; `None` when it
/// would fail before setting one, or for other codecs.
#[must_use]
pub fn picture_size(codec: CodecName, data: &[u8]) -> Option<(u32, u32)> {
    if codec == codec_names::MJPEG {
        jpeg_size(data)
    } else if codec == codec_names::PNG {
        png_size(data)
    } else {
        None
    }
}

/// The first start-of-frame segment's size, reached through the marker
/// segments after the start of image.
fn jpeg_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut at = data.windows(2).position(|pair| pair == [0xFF, 0xD8])? + 2;
    loop {
        // Fill bytes, then the marker.
        while *data.get(at)? == 0xFF && *data.get(at + 1)? == 0xFF {
            at += 1;
        }
        if *data.get(at)? != 0xFF {
            at += 1;
            continue;
        }
        let marker = *data.get(at + 1)?;
        at += 2;
        match marker {
            // Standalone markers.
            0x01 | 0xD0..=0xD8 => continue,
            // Start of scan or end of image before a frame header.
            0xDA | 0xD9 => return None,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF | 0xF7 => {
                let segment = data.get(at..at + 7)?;
                let height = u32::from(u16::from_be_bytes([segment[3], segment[4]]));
                let width = u32::from(u16::from_be_bytes([segment[5], segment[6]]));
                return (width > 0 && height > 0).then_some((width, height));
            }
            _ => {
                let length = usize::from(u16::from_be_bytes([*data.get(at)?, *data.get(at + 1)?]));
                at += length;
            }
        }
    }
}

/// `IHDR`'s size, when image data follows it.
fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    let mut at = PNG_SIGNATURE.len();
    if !data.starts_with(&PNG_SIGNATURE) {
        return None;
    }
    let mut size = None;
    while let Some(header) = data.get(at..at + 8) {
        let length = usize::try_from(u32::from_be_bytes([
            header[0], header[1], header[2], header[3],
        ]))
        .ok()?;
        let body = data.get(at + 8..at + 8 + length)?;
        match &header[4..8] {
            b"IHDR" if length >= 8 => {
                let width = u32::from_be_bytes([body[0], body[1], body[2], body[3]]);
                let height = u32::from_be_bytes([body[4], body[5], body[6], body[7]]);
                size = (width > 0 && height > 0).then_some((width, height));
            }
            b"IDAT" => return size,
            b"IEND" => return None,
            _ => {}
        }
        at += 12 + length;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_frame_after_other_segments() {
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 4, 0, 0];
        jpeg.extend([0xFF, 0xC2, 0, 11, 8, 0, 24, 0, 32, 3]);
        assert_eq!(picture_size(codec_names::MJPEG, &jpeg), Some((32, 24)));
        assert_eq!(
            picture_size(codec_names::MJPEG, &[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]),
            None,
            "scan before frame"
        );
    }

    #[test]
    fn png_needs_image_data() {
        let mut png = PNG_SIGNATURE.to_vec();
        png.extend([0, 0, 0, 13]);
        png.extend(b"IHDR");
        png.extend([0, 0, 0, 64, 0, 0, 0, 48, 8, 2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(picture_size(codec_names::PNG, &png), None, "no IDAT");
        png.extend([0, 0, 0, 0]);
        png.extend(b"IDAT");
        png.extend([0, 0, 0, 0]);
        assert_eq!(picture_size(codec_names::PNG, &png), Some((64, 48)));
    }
}
