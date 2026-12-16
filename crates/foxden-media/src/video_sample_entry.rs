//! `VideoSampleEntry`: an MP4 visual sample entry for a video stream read
//! from Matroska, as ffmpeg's mov muxer writes it (`mov_write_video_tag`)
//! less the `btrt` box, whose rates need the whole stream.

use foxden_probe::DoviRecord;
use foxden_probe::StreamInfo;

use crate::box_writer::BoxWriter;
use crate::colour_codes::ColourCodes;
use crate::remux_error::RemuxError;
use crate::vp9_config::Vp9Config;

/// HEVC NAL unit types of the parameter set arrays marked complete in
/// `hvc1` (VPS, SPS, PPS).
const PARAMETER_SETS: [u8; 3] = [32, 33, 34];

/// Whether a Dolby Vision stream keeps its signalling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DolbyVisionSignal {
    /// `dvh1` for profile 5, the base codec's entry plus the record for
    /// the others.
    Keep,
    /// The base codec's entry alone (for clients without Dolby Vision).
    Drop,
}

/// A visual sample entry's contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VideoSampleEntry {
    pub fourcc: [u8; 4],
    pub width: u16,
    pub height: u16,
    /// The codec configuration box: its type and payload.
    pub config_kind: [u8; 4],
    pub config: Vec<u8>,
    /// The `fiel` value, when the field order is known (not for H.264).
    pub field: Option<u16>,
    /// `colr` codes, when all are known.
    pub colour: Option<ColourCodes>,
    /// The Dolby Vision record box: its type and payload.
    pub dolby_vision: Option<([u8; 4], [u8; 24])>,
    /// `pasp`: horizontal and vertical spacing.
    pub pixel_aspect: Option<(u32, u32)>,
    /// The stream's `encoder` tag, at most 31 bytes (ffmpeg's compressor
    /// name).
    pub compressor: Vec<u8>,
}

impl VideoSampleEntry {
    /// The entry for a Matroska video stream from its probe and
    /// `CodecPrivate`.
    ///
    /// # Errors
    /// The codec is not packaged natively, or its configuration is
    /// missing or invalid.
    pub fn from_matroska(
        stream: &StreamInfo,
        codec_private: &[u8],
        dolby_vision: DolbyVisionSignal,
    ) -> Result<Self, RemuxError> {
        let codec = stream.codec_name.as_deref().unwrap_or_default();
        let missing = || RemuxError::MissingConfig(codec.to_owned());
        let dovi = stream
            .side_data_list
            .iter()
            .find_map(|side_data| side_data.dovi.as_ref())
            .filter(|_| dolby_vision == DolbyVisionSignal::Keep);
        let (fourcc, config_kind, config) = match codec {
            "h264" if codec_private.first() == Some(&1) => {
                (*b"avc1", *b"avcC", codec_private.to_vec())
            }
            "hevc" if codec_private.first() == Some(&1) => {
                if dovi.is_some_and(|record| record.dv_profile == 5) {
                    (*b"dvh1", *b"hvcC", codec_private.to_vec())
                } else {
                    (
                        *b"hvc1",
                        *b"hvcC",
                        complete_arrays(codec_private).ok_or_else(missing)?,
                    )
                }
            }
            "av1" if codec_private.len() >= 4 => (*b"av01", *b"av1C", codec_private.to_vec()),
            "vp9" => (
                *b"vp09",
                *b"vpcC",
                Vp9Config::from_stream(stream)?.to_payload(),
            ),
            "h264" | "hevc" | "av1" => return Err(missing()),
            _ => return Err(RemuxError::UnsupportedCodec(codec.to_owned())),
        };
        let colour = ColourCodes::from_stream(stream);
        Ok(Self {
            fourcc,
            width: dimension(stream.width),
            height: dimension(stream.height),
            config_kind,
            config,
            field: field_value(stream.field_order.as_deref()).filter(|_| codec != "h264"),
            colour: colour.is_complete().then_some(colour),
            dolby_vision: dovi.map(dolby_vision_box),
            pixel_aspect: pixel_aspect(stream.sample_aspect_ratio.as_deref()),
            compressor: compressor(stream),
        })
    }

    /// The whole entry box.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut writer = BoxWriter::new();
        writer.open(&self.fourcc);
        writer.zeros(6);
        writer.u16(1); // data reference index
        writer.zeros(16); // version, revision, vendor, qualities
        writer.u16(self.width);
        writer.u16(self.height);
        writer.u32(0x0048_0000); // 72 dpi
        writer.u32(0x0048_0000);
        writer.u32(0);
        writer.u16(1); // frames per sample
        writer.u8(u8::try_from(self.compressor.len()).unwrap_or(0));
        writer.bytes(&self.compressor);
        writer.zeros(31 - self.compressor.len());
        writer.u16(0x18); // depth
        writer.u16(0xFFFF);
        writer.leaf(&self.config_kind, &self.config);
        if let Some(field) = self.field {
            writer.leaf(b"fiel", &field.to_be_bytes());
        }
        if let Some(colour) = &self.colour {
            writer.open(b"colr");
            writer.bytes(b"nclx");
            writer.u16(colour.primaries);
            writer.u16(colour.transfer);
            writer.u16(colour.matrix);
            writer.u8(u8::from(colour.full_range) << 7);
            writer.close();
        }
        if let Some((kind, record)) = &self.dolby_vision {
            writer.leaf(kind, record);
        }
        if let Some((horizontal, vertical)) = self.pixel_aspect {
            writer.open(b"pasp");
            writer.u32(horizontal);
            writer.u32(vertical);
            writer.close();
        }
        writer.close();
        writer.into_bytes()
    }
}

/// The `encoder` tag (any case), cut to 31 bytes at a character boundary.
fn compressor(stream: &StreamInfo) -> Vec<u8> {
    let Some((_, name)) = stream
        .tags
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("encoder"))
    else {
        return Vec::new();
    };
    let mut end = name.len().min(31);
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    name.as_bytes()[..end].to_vec()
}

fn dimension(value: Option<u32>) -> u16 {
    value
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(0)
}

/// `hvcC` with the parameter set arrays marked complete (ffmpeg rewrites
/// it so for `hvc1`); `None` when the record is cut short.
fn complete_arrays(record: &[u8]) -> Option<Vec<u8>> {
    let mut record = record.to_vec();
    let count = usize::from(*record.get(22)?);
    let mut position = 23;
    for _ in 0..count {
        let header = record.get_mut(position)?;
        if PARAMETER_SETS.contains(&(*header & 0x3F)) {
            *header |= 0x80;
        }
        let nal_count = usize::from(u16::from_be_bytes([
            *record.get(position + 1)?,
            *record.get(position + 2)?,
        ]));
        position += 3;
        for _ in 0..nal_count {
            let length = usize::from(u16::from_be_bytes([
                *record.get(position)?,
                *record.get(position + 1)?,
            ]));
            position += 2 + length;
        }
    }
    (position <= record.len()).then_some(record)
}

/// ffmpeg's `fiel` values by field order.
fn field_value(field_order: Option<&str>) -> Option<u16> {
    match field_order? {
        "progressive" => Some(0x0100),
        "tt" => Some(0x0201),
        "bb" => Some(0x0206),
        "tb" => Some(0x0209),
        "bt" => Some(0x020E),
        _ => None,
    }
}

/// A sample aspect ratio "num:den" with both terms set.
fn pixel_aspect(ratio: Option<&str>) -> Option<(u32, u32)> {
    let (horizontal, vertical) = ratio?.split_once(':')?;
    let horizontal: u32 = horizontal.parse().ok()?;
    let vertical: u32 = vertical.parse().ok()?;
    (horizontal != 0 && vertical != 0).then_some((horizontal, vertical))
}

/// The record box as `ff_isom_put_dvcc_dvvc` packs it.
fn dolby_vision_box(record: &DoviRecord) -> ([u8; 4], [u8; 24]) {
    let kind = match record.dv_profile {
        0..=7 => *b"dvcC",
        8..=10 => *b"dvvC",
        _ => *b"dvwC",
    };
    let compression = match record.dv_md_compression.as_str() {
        "limited" => 1,
        "reserved" => 2,
        "extended" => 3,
        _ => 0,
    };
    let bits = (u16::from(record.dv_profile & 0x7F) << 9)
        | (u16::from(record.dv_level & 0x3F) << 3)
        | (u16::from(record.rpu_present_flag & 1) << 2)
        | (u16::from(record.el_present_flag & 1) << 1)
        | u16::from(record.bl_present_flag & 1);
    let mut payload = [0_u8; 24];
    payload[0] = record.dv_version_major;
    payload[1] = record.dv_version_minor;
    payload[2..4].copy_from_slice(&bits.to_be_bytes());
    payload[4] = ((record.dv_bl_signal_compatibility_id & 0x0F) << 4) | (compression << 2);
    (kind, payload)
}
