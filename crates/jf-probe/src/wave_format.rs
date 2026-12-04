//! `WaveFormat`: a `WAVEFORMATEX` (or `WAVEFORMATEXTENSIBLE`) header as
//! ffmpeg reads it (`ff_get_wav_header`), shared by WAV and by Matroska's
//! ACM compatibility tracks.

use crate::CodecName;
use crate::codec_names;
use crate::codec_tag::CodecTag;

/// The base of the `KSDATAFORMAT_SUBTYPE_*` GUIDs (and two variants
/// ffmpeg accepts): bytes 4..16 of a subformat that carries a format tag in
/// its first four bytes.
const TAG_GUID_BASES: [[u8; 12]; 3] = [
    [
        0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71,
    ],
    [
        0x21, 0x07, 0xD3, 0x11, 0x86, 0x44, 0xC8, 0xC1, 0xCA, 0x00, 0x00, 0x00,
    ],
    [
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA,
    ],
];

/// Subformat GUIDs of codecs without a format tag (`ff_codec_wav_guids`).
const CODEC_GUIDS: [([u8; 16], CodecName); 3] = [
    (
        [
            0x2C, 0x80, 0x6D, 0xE0, 0x46, 0xDB, 0xCF, 0x11, 0xB4, 0xD1, 0x00, 0x80, 0x5F, 0x6C,
            0xBB, 0xEA,
        ],
        codec_names::AC3,
    ),
    (
        [
            0xAF, 0x87, 0xFB, 0xA7, 0x02, 0x2D, 0xFB, 0x42, 0xA4, 0xD4, 0x05, 0xCD, 0x93, 0x84,
            0x3B, 0xDD,
        ],
        codec_names::EAC3,
    ),
    (
        [
            0x2B, 0x80, 0x6D, 0xE0, 0x46, 0xDB, 0xCF, 0x11, 0xB4, 0xD1, 0x00, 0x80, 0x5F, 0x6C,
            0xBB, 0xEA,
        ],
        codec_names::MP2,
    ),
];

/// The format header's fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WaveFormat {
    pub tag: CodecTag,
    /// `None` for tags we do not map (the caller decides what that means).
    pub codec: Option<CodecName>,
    pub channels: u16,
    pub sample_rate: u32,
    /// Bits per second (the header's byte rate × 8).
    pub bit_rate: u64,
    pub block_align: u16,
    pub bits_per_sample: u16,
    /// `cbSize` bytes beyond the extensible part (ffmpeg's extradata size).
    pub extra_size: usize,
    /// The first two extra bytes, when present.
    pub extra_word: Option<u16>,
    /// `dwChannelMask` of an extensible header (0 otherwise or unset).
    pub channel_mask: u32,
}

impl WaveFormat {
    /// Parses a little-endian format chunk; `None` when too short, XMA
    /// (0x0165, a different layout) or with a zero sample rate.
    #[must_use]
    pub fn parse(data: &[u8]) -> Option<Self> {
        if data.len() < 14 {
            return None;
        }
        let word = |at: usize| u16::from_le_bytes([data[at], data[at + 1]]);
        let long =
            |at: usize| u32::from_le_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let id = word(0);
        if id == 0x0165 {
            return None;
        }
        let mut format = Self {
            tag: CodecTag(if id == 0xFFFE { 0 } else { u32::from(id) }),
            codec: None,
            channels: word(2),
            sample_rate: long(4),
            bit_rate: u64::from(long(8)) * 8,
            block_align: word(12),
            bits_per_sample: if data.len() == 14 { 8 } else { word(14) },
            extra_size: 0,
            extra_word: None,
            channel_mask: 0,
        };
        if id != 0xFFFE {
            format.codec = codec_of_tag(u32::from(id), format.bits_per_sample);
        }
        if data.len() >= 18 {
            let mut extra = usize::from(word(16)).min(data.len() - 18);
            let mut at = 18;
            if extra >= 22 && id == 0xFFFE {
                format.extensible(&data[18..40]);
                extra -= 22;
                at += 22;
            }
            format.extra_size = extra;
            format.extra_word = (extra >= 2).then(|| word(at));
        }
        (format.sample_rate > 0).then_some(format)
    }

    /// `parse_waveformatex`: valid bits, then the codec from the subformat.
    fn extensible(&mut self, data: &[u8]) {
        let valid_bits = u16::from_le_bytes([data[0], data[1]]);
        if valid_bits != 0 {
            self.bits_per_sample = valid_bits;
        }
        self.channel_mask = u32::from_le_bytes([data[2], data[3], data[4], data[5]]);
        let guid: [u8; 16] = data[6..22].try_into().unwrap_or_default();
        if TAG_GUID_BASES.iter().any(|base| guid[4..] == *base) {
            let tag = u32::from_le_bytes([guid[0], guid[1], guid[2], guid[3]]);
            self.tag = CodecTag(tag);
            self.codec = codec_of_tag(tag, self.bits_per_sample);
        } else {
            self.codec = CODEC_GUIDS
                .iter()
                .find(|(known, _)| *known == guid)
                .map(|(_, codec)| *codec);
        }
    }
}

/// `ff_wav_codec_get_id` for the tags we map; PCM picks its codec from the
/// bits per sample (rounded up to bytes).
fn codec_of_tag(tag: u32, bits: u16) -> Option<CodecName> {
    let bytes = bits.div_ceil(8);
    match tag {
        0x0001 => match bytes {
            1 => Some(codec_names::PCM_U8),
            2 => Some(codec_names::PCM_S16LE),
            3 => Some(codec_names::PCM_S24LE),
            4 => Some(codec_names::PCM_S32LE),
            8 => Some(codec_names::PCM_S64LE),
            _ => None,
        },
        0x0003 => match bytes {
            4 => Some(codec_names::PCM_F32LE),
            8 => Some(codec_names::PCM_F64LE),
            _ => None,
        },
        0x0006 => Some(codec_names::PCM_ALAW),
        0x0007 => Some(codec_names::PCM_MULAW),
        0x0050 => Some(codec_names::MP2),
        0x0055 => Some(codec_names::MP3),
        0x00FF => Some(codec_names::AAC),
        0x0161 => Some(codec_names::WMAV2),
        0x2000 => Some(codec_names::AC3),
        0x2001 => Some(codec_names::DTS),
        0xF1AC => Some(codec_names::FLAC),
        _ => None,
    }
}

/// `av_get_bits_per_sample` for the codecs WAV probing handles natively
/// (all exact: one value per sample per channel).
#[must_use]
pub fn bits_per_sample(codec: CodecName) -> Option<u64> {
    Some(match codec.name {
        "pcm_u8" | "pcm_alaw" | "pcm_mulaw" => 8,
        "pcm_s16le" => 16,
        "pcm_s24le" => 24,
        "pcm_s32le" | "pcm_f32le" => 32,
        "pcm_s64le" | "pcm_f64le" => 64,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(id: u16, channels: u16, bits: u16) -> Vec<u8> {
        let mut data = Vec::new();
        data.extend_from_slice(&id.to_le_bytes());
        data.extend_from_slice(&channels.to_le_bytes());
        data.extend_from_slice(&48_000_u32.to_le_bytes());
        data.extend_from_slice(&(48_000 * u32::from(channels) * u32::from(bits) / 8).to_le_bytes());
        data.extend_from_slice(&(channels * bits / 8).to_le_bytes());
        data.extend_from_slice(&bits.to_le_bytes());
        data
    }

    #[test]
    fn plain_and_extensible() {
        let plain = WaveFormat::parse(&header(1, 2, 24)).expect("pcm");
        assert_eq!(
            (plain.codec, plain.tag.hex(), plain.bit_rate),
            (Some(codec_names::PCM_S24LE), "0x0001".to_owned(), 2_304_000)
        );
        let mut extensible = header(0xFFFE, 6, 32);
        extensible.extend_from_slice(&22_u16.to_le_bytes());
        extensible.extend_from_slice(&24_u16.to_le_bytes());
        extensible.extend_from_slice(&0x3F_u32.to_le_bytes());
        extensible.extend_from_slice(&[1, 0, 0, 0]);
        extensible.extend_from_slice(&TAG_GUID_BASES[0]);
        let format = WaveFormat::parse(&extensible).expect("extensible");
        assert_eq!(
            format.codec,
            Some(codec_names::PCM_S24LE),
            "valid bits pick the codec"
        );
        assert_eq!(format.tag.hex(), "0x0001");
        assert_eq!(format.channels, 6);
        assert_eq!(WaveFormat::parse(&header(0x0165, 2, 16)), None, "XMA");
        assert_eq!(
            WaveFormat::parse(&header(0x1234, 2, 16)).and_then(|format| format.codec),
            None
        );
    }
}
