//! `AttachedPicture`: a FLAC `PICTURE` block (also base64 in Vorbis
//! comments) as ffmpeg turns it into an attached-picture stream
//! (`ff_flac_parse_picture`).

use std::collections::BTreeMap;

use crate::CodecName;
use crate::Disposition;
use crate::StreamInfo;
use crate::codec_names;
use crate::codec_tag::CodecTag;
use crate::picture_size;
use crate::rational::Rational;

/// `ff_id3v2_picture_types`, by picture type.
pub const PICTURE_TYPES: [&str; 21] = [
    "Other",
    "32x32 pixels 'file icon'",
    "Other file icon",
    "Cover (front)",
    "Cover (back)",
    "Leaflet page",
    "Media (e.g. label side of CD)",
    "Lead artist/lead performer/soloist",
    "Artist/performer",
    "Conductor",
    "Band/Orchestra",
    "Composer",
    "Lyricist/text writer",
    "Recording Location",
    "During recording",
    "During performance",
    "Movie/video screen capture",
    "A bright coloured fish",
    "Illustration",
    "Band/artist logotype",
    "Publisher/Studio logotype",
];

/// `ff_id3v2_mime_tags`: exact MIME types.
const MIME_TYPES: [(&str, CodecName); 8] = [
    ("image/gif", codec_names::GIF),
    ("image/jpeg", codec_names::MJPEG),
    ("image/jpg", codec_names::MJPEG),
    ("image/png", codec_names::PNG),
    ("image/tiff", codec_names::TIFF),
    ("image/bmp", codec_names::BMP),
    ("JPG", codec_names::MJPEG),
    ("PNG", codec_names::PNG),
];

pub const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1A, b'\n'];
/// ffmpeg's limit for a picture longer than its block.
const MAX_TRUNCATED: u32 = 500 * 1024 * 1024;

/// One embedded picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedPicture {
    pub codec: CodecName,
    pub width: u32,
    pub height: u32,
    /// The picture type's name (ffmpeg's `comment` tag).
    pub kind: &'static str,
    pub description: Option<String>,
    /// Picture bytes past the end of the block (old muxers wrote a 24-bit
    /// block size for larger pictures).
    pub overflow: u32,
    /// The picture file; empty when it overflows the block.
    pub data: Vec<u8>,
}

/// How far a picture of `length` bytes runs past the `left` bytes of its
/// block; `None` when the length is invalid.
const fn overflow(length: u32, left: u32, allow_overflow: bool) -> Option<u32> {
    if length != 0 && length <= left {
        return Some(0);
    }
    if length > MAX_TRUNCATED || !allow_overflow || length & 0x00FF_FFFF != left {
        return None;
    }
    Some(length - left)
}

impl AttachedPicture {
    /// Parses a picture block. `None` for blocks ffmpeg skips with a
    /// warning (unknown MIME type, too short). With
    /// `allow_overflow`, a picture longer than the block is accepted when
    /// its length matches the block in the low 24 bits.
    #[must_use]
    pub fn parse(block: &[u8], allow_overflow: bool) -> Option<Self> {
        if block.len() < 34 {
            return None;
        }
        let long = |at: usize| {
            block
                .get(at..at + 4)
                .map(|bytes| u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        };
        let kind = PICTURE_TYPES
            .get(usize::try_from(long(0)?).ok()?)
            .copied()
            .unwrap_or(PICTURE_TYPES[0]);
        let mime_length = usize::try_from(long(4)?).ok()?;
        if mime_length == 0 || mime_length >= 64 || mime_length + 24 > block.len() - 8 {
            return None;
        }
        let mime = &block[8..8 + mime_length];
        let mut codec = MIME_TYPES
            .iter()
            .find(|(name, _)| name.as_bytes() == mime)
            .map(|(_, codec)| *codec)?;
        let mut at = 8 + mime_length;
        let description_length = usize::try_from(long(at)?).ok()?;
        at += 4;
        if description_length > (block.len() - at).saturating_sub(20) {
            return None;
        }
        let description =
            (description_length > 0).then(|| text_to_nul(&block[at..at + description_length]));
        at += description_length;
        let (width, height) = (long(at)?, long(at + 4)?);
        at += 16;
        let length = long(at)?;
        at += 4;
        let left = u32::try_from(block.len() - at).unwrap_or(u32::MAX);
        let overflow = overflow(length, left, allow_overflow)?;
        if block[at..].starts_with(&PNG_SIGNATURE) {
            codec = codec_names::PNG;
        }
        // The decoder's size replaces the block's.
        let (width, height) =
            picture_size::picture_size(codec, &block[at..]).unwrap_or((width, height));
        let data = if overflow == 0 {
            let end = at + usize::try_from(length).unwrap_or(usize::MAX);
            block.get(at..end).map(<[u8]>::to_vec).unwrap_or_default()
        } else {
            Vec::new()
        };
        Some(Self {
            codec,
            width,
            height,
            kind,
            description,
            overflow,
            data,
        })
    }

    /// The picture's bytes for the stream at `index`, when complete.
    #[must_use]
    pub fn embedded(&self, index: usize) -> Option<crate::EmbeddedPicture> {
        (!self.data.is_empty()).then(|| crate::EmbeddedPicture {
            stream_index: index,
            data: self.data.clone(),
        })
    }

    /// The attached-picture stream. Its frame rate is ffmpeg's fallback
    /// for video without one (the inverse time base).
    #[must_use]
    pub fn stream_info(&self, index: usize) -> StreamInfo {
        attached_picture_stream(
            index,
            Some(self.codec),
            (self.width, self.height),
            self.tags(),
        )
    }

    fn tags(&self) -> BTreeMap<String, String> {
        let mut tags = BTreeMap::from([("comment".to_owned(), self.kind.to_owned())]);
        if let Some(description) = &self.description {
            tags.insert("title".to_owned(), description.clone());
        }
        tags
    }
}

/// Text up to its first NUL.
fn text_to_nul(text: &[u8]) -> String {
    let end = text
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(text.len());
    String::from_utf8_lossy(&text[..end]).into_owned()
}

/// A video stream holding one picture (`ff_add_attached_pic`): time base
/// 1/90000, `r_frame_rate` 90000/1 (`avformat_find_stream_info`'s fallback).
#[must_use]
pub fn attached_picture_stream(
    index: usize,
    codec: Option<CodecName>,
    (width, height): (u32, u32),
    tags: BTreeMap<String, String>,
) -> StreamInfo {
    let time_base = Rational {
        num: 1,
        den: 90_000,
    };
    StreamInfo {
        index,
        codec_name: codec.map(|codec| codec.name.to_owned()),
        codec_long_name: codec.map(|codec| codec.long_name.to_owned()),
        codec_type: Some("video".to_owned()),
        codec_tag_string: Some(CodecTag::default().text()),
        codec_tag: Some(CodecTag::default().hex()),
        // ffprobe prints a picture's size even when no decoder set one.
        width: Some(width),
        height: Some(height),
        r_frame_rate: Some(
            Rational {
                num: time_base.den,
                den: time_base.num,
            }
            .to_string(),
        ),
        avg_frame_rate: Some(Rational::UNKNOWN.to_string()),
        time_base: Some(time_base.to_string()),
        disposition: Disposition {
            attached_pic: 1,
            ..Disposition::default()
        },
        tags,
        ..StreamInfo::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(mime: &str, description: &str, data: &[u8], length: u32) -> Vec<u8> {
        let mut block = 3_u32.to_be_bytes().to_vec();
        block.extend_from_slice(&u32::try_from(mime.len()).expect("short").to_be_bytes());
        block.extend_from_slice(mime.as_bytes());
        block.extend_from_slice(
            &u32::try_from(description.len())
                .expect("short")
                .to_be_bytes(),
        );
        block.extend_from_slice(description.as_bytes());
        for value in [600_u32, 400, 24, 0, length] {
            block.extend_from_slice(&value.to_be_bytes());
        }
        block.extend_from_slice(data);
        block
    }

    #[test]
    fn types_signatures_and_overflow() {
        let jpeg =
            AttachedPicture::parse(&block("image/jpeg", "Front", &[0xFF, 0xD8, 0xFF], 3), false)
                .expect("jpeg");
        assert_eq!(
            (jpeg.codec, jpeg.kind, jpeg.width),
            (codec_names::MJPEG, "Cover (front)", 600)
        );
        assert_eq!(jpeg.description.as_deref(), Some("Front"));
        let png_as_jpeg =
            AttachedPicture::parse(&block("image/jpeg", "", &PNG_SIGNATURE, 8), false)
                .expect("png");
        assert_eq!(png_as_jpeg.codec, codec_names::PNG, "the signature wins");
        assert_eq!(png_as_jpeg.description, None);
        assert_eq!(
            AttachedPicture::parse(&block("image/webp", "", &[1], 1), false),
            None,
            "unknown type"
        );
        let long = block("image/png", "", &[1, 2, 3], 0x0100_0003);
        assert_eq!(AttachedPicture::parse(&long, false), None);
        assert_eq!(
            AttachedPicture::parse(&long, true).map(|picture| picture.overflow),
            Some(0x0100_0000)
        );
    }
}
