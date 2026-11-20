//! `MpegAudioHeader`: an MPEG audio frame header
//! (`avpriv_mpegaudio_decode_header`, `ff_mpa_check_header`).

use crate::CodecName;
use crate::codec_names;

/// Header bits that stay the same from frame to frame (`MP3_MASK`).
pub const SAME_HEADER_MASK: u32 = 0xFFFE_0CCF;

/// `ff_mpa_bitrate_tab[lsf][layer - 1][index]`, in kbit/s.
const BIT_RATES: [[[u32; 15]; 3]; 2] = [
    [
        [
            0, 32, 64, 96, 128, 160, 192, 224, 256, 288, 320, 352, 384, 416, 448,
        ],
        [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384,
        ],
        [
            0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320,
        ],
    ],
    [
        [
            0, 32, 48, 56, 64, 80, 96, 112, 128, 144, 160, 176, 192, 224, 256,
        ],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
        [0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160],
    ],
];
const SAMPLE_RATES: [u32; 3] = [44_100, 48_000, 32_000];

/// A decoded frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MpegAudioHeader {
    pub raw: u32,
    /// MPEG-2 or 2.5 ("low sampling frequency").
    pub lsf: bool,
    pub layer: u8,
    pub sample_rate: u32,
    pub channels: u32,
    /// Bits per second; 0 for free-format frames.
    pub bit_rate: u32,
    /// Bytes including the header; `None` for free-format frames.
    pub frame_size: Option<u32>,
}

impl MpegAudioHeader {
    /// Decodes a header, or `None` if it is not a valid one.
    #[must_use]
    pub fn decode(raw: u32) -> Option<Self> {
        if raw & 0xFFE0_0000 != 0xFFE0_0000
            || raw & (3 << 19) == 1 << 19
            || raw & (3 << 17) == 0
            || raw & (0xF << 12) == 0xF << 12
            || raw & (3 << 10) == 3 << 10
        {
            return None;
        }
        let (lsf, mpeg25) = if raw & (1 << 20) != 0 {
            (raw & (1 << 19) == 0, false)
        } else {
            (true, true)
        };
        let layer = 4 - u8::try_from((raw >> 17) & 3).ok()?;
        let shift = u32::from(lsf) + u32::from(mpeg25);
        let sample_rate = SAMPLE_RATES[usize::try_from((raw >> 10) & 3).ok()?] >> shift;
        let index = usize::try_from((raw >> 12) & 0xF).ok()?;
        let padding = (raw >> 9) & 1;
        let channels = if (raw >> 6) & 3 == 3 { 1 } else { 2 };
        let kbits = BIT_RATES[usize::from(lsf)][usize::from(layer - 1)][index];
        let frame_size = (index != 0).then(|| match layer {
            1 => (kbits * 12_000 / sample_rate + padding) * 4,
            2 => kbits * 144_000 / sample_rate + padding,
            _ => kbits * 144_000 / (sample_rate << u32::from(lsf)) + padding,
        });
        Some(Self {
            raw,
            lsf,
            layer,
            sample_rate,
            channels,
            bit_rate: kbits * 1000,
            frame_size,
        })
    }

    /// Samples per frame.
    #[must_use]
    pub fn samples_per_frame(&self) -> u32 {
        match self.layer {
            1 => 384,
            2 => 1152,
            _ if self.lsf => 576,
            _ => 1152,
        }
    }

    /// The codec the MPEG audio parser reports for this layer.
    #[must_use]
    pub fn codec(&self) -> CodecName {
        match self.layer {
            1 => codec_names::MP1,
            2 => codec_names::MP2,
            _ => codec_names::MP3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headers() {
        // MPEG-1 layer 3, 128 kbit/s, 44.1 kHz, joint stereo.
        let header = MpegAudioHeader::decode(0xFFFB_9064).expect("valid");
        assert_eq!(
            (
                header.layer,
                header.sample_rate,
                header.bit_rate,
                header.channels
            ),
            (3, 44_100, 128_000, 2)
        );
        assert_eq!(header.frame_size, Some(417));
        assert_eq!(header.samples_per_frame(), 1152);
        // MPEG-2 layer 3, 32 kbit/s, 22.05 kHz, mono.
        let header = MpegAudioHeader::decode(0xFFF3_40C4).expect("valid");
        assert_eq!(
            (
                header.lsf,
                header.sample_rate,
                header.channels,
                header.samples_per_frame()
            ),
            (true, 22_050, 1, 576)
        );
        assert_eq!(
            MpegAudioHeader::decode(0xFFFB_F064),
            None,
            "bad bit rate index"
        );
        assert_eq!(MpegAudioHeader::decode(0x4944_3304), None, "ID3");
    }
}
