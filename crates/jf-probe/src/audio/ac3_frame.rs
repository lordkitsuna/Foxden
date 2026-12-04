//! `Ac3Frame`: an AC-3 or E-AC-3 sync frame's header (`ff_ac3_parse_header`,
//! E-AC-3's bit stream information up to its additional info), for what
//! the decoder reports after the first packet: layout, bit rate and the
//! Atmos profile.

use crate::audio::audio_params::AudioParams;
use crate::audio::channel_layout;
use crate::audio::channel_layout::ChannelLayout;
use crate::bit_reader::BitReader;

const SYNC_WORD: u32 = 0x0B77;
/// `ff_ac3_sample_rate_tab`, `ff_ac3_bitrate_tab` (kbit/s), E-AC-3 blocks
/// per frame by `numblkscod`.
const SAMPLE_RATES: [u32; 3] = [48_000, 44_100, 32_000];
const BIT_RATES: [u64; 19] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];
const BLOCKS: [u32; 4] = [1, 2, 3, 6];
/// `ff_ac3_channel_layout_tab` by `acmod`, and its full-bandwidth channels.
const LAYOUTS: [u64; 8] = [
    channel_layout::STEREO,
    channel_layout::MONO,
    channel_layout::STEREO,
    channel_layout::SURROUND,
    channel_layout::TWO_ONE,
    channel_layout::FOUR_POINT_ZERO,
    channel_layout::TWO_TWO,
    channel_layout::FIVE_POINT_ZERO,
];
/// `ff_eac3_custom_channel_map_locations`: what each `chanmap` bit (from
/// the top) adds.
const CHANNEL_MAP: [u64; 16] = [
    channel_layout::FRONT_LEFT,
    channel_layout::FRONT_CENTER,
    channel_layout::FRONT_RIGHT,
    channel_layout::SIDE_LEFT,
    channel_layout::SIDE_RIGHT,
    channel_layout::FRONT_LEFT_OF_CENTER | channel_layout::FRONT_RIGHT_OF_CENTER,
    channel_layout::BACK_LEFT | channel_layout::BACK_RIGHT,
    channel_layout::BACK_CENTER,
    channel_layout::TOP_CENTER,
    channel_layout::SURROUND_DIRECT_LEFT | channel_layout::SURROUND_DIRECT_RIGHT,
    channel_layout::WIDE_LEFT | channel_layout::WIDE_RIGHT,
    channel_layout::TOP_FRONT_LEFT | channel_layout::TOP_FRONT_RIGHT,
    channel_layout::TOP_FRONT_CENTER,
    channel_layout::TOP_BACK_LEFT | channel_layout::TOP_BACK_RIGHT,
    channel_layout::LOW_FREQUENCY_2,
    channel_layout::LOW_FREQUENCY,
];
/// E-AC-3 frame types.
const INDEPENDENT: u32 = 0;
const DEPENDENT: u32 = 1;
const AC3_CONVERT: u32 = 2;
/// `EAC3_MAX_CHANNELS`.
const MAX_CHANNELS: u32 = 16;

/// One frame's header fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Frame {
    pub enhanced: bool,
    /// E-AC-3 frame type; AC-3 frames count as converted.
    pub frame_type: u32,
    pub substream_id: u32,
    pub frame_size: usize,
    pub sample_rate: u32,
    pub blocks: u32,
    pub channel_mode: u32,
    pub lfe: bool,
    pub bit_rate: u64,
    /// A dependent frame's custom channel map.
    pub channel_map: Option<u32>,
    /// The first additional-info byte's low bit (`flag_ec3_extension_type_a`).
    pub atmos: bool,
}

impl Ac3Frame {
    /// Parses the frame at the start of `data`.
    #[must_use]
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut bits = BitReader::new(data);
        if bits.read(16)? != SYNC_WORD {
            return None;
        }
        let bitstream_id = (u32::from(*data.get(5)?) >> 3) & 0x1F;
        match bitstream_id {
            0..=10 => Self::parse_ac3(&mut bits, bitstream_id),
            11..=16 => Self::parse_eac3(&mut bits),
            _ => None,
        }
    }

    fn parse_ac3(bits: &mut BitReader<'_>, bitstream_id: u32) -> Option<Self> {
        bits.skip(16)?; // CRC
        let sample_rate_code = usize::try_from(bits.read(2)?).ok()?;
        let frame_size_code = usize::try_from(bits.read(6)?).ok()?;
        if sample_rate_code == 3 || frame_size_code > 37 {
            return None;
        }
        bits.skip(5 + 3)?; // bsid, bsmod
        let channel_mode = bits.read(3)?;
        if channel_mode == 2 {
            bits.skip(2)?; // Dolby surround mode
        } else {
            if channel_mode & 1 == 1 && channel_mode != 1 {
                bits.skip(2)?;
            }
            if channel_mode & 4 != 0 {
                bits.skip(2)?;
            }
        }
        let lfe = bits.flag()?;
        let shift = bitstream_id.max(8) - 8;
        Some(Self {
            enhanced: false,
            frame_type: AC3_CONVERT,
            substream_id: 0,
            frame_size: frame_size(frame_size_code, sample_rate_code),
            sample_rate: SAMPLE_RATES[sample_rate_code] >> shift,
            blocks: 6,
            channel_mode,
            lfe,
            bit_rate: (BIT_RATES[frame_size_code >> 1] * 1000) >> shift,
            channel_map: None,
            atmos: false,
        })
    }

    fn parse_eac3(bits: &mut BitReader<'_>) -> Option<Self> {
        let frame_type = bits.read(2)?;
        if frame_type == 3 {
            return None;
        }
        let substream_id = bits.read(3)?;
        let frame_size = (usize::try_from(bits.read(11)?).ok()? + 1) * 2;
        let sample_rate_code = bits.read(2)?;
        let (sample_rate, blocks) = if sample_rate_code == 3 {
            let code = usize::try_from(bits.read(2)?).ok()?;
            (*SAMPLE_RATES.get(code)? / 2, 6)
        } else {
            let blocks = BLOCKS[usize::try_from(bits.read(2)?).ok()?];
            (
                SAMPLE_RATES[usize::try_from(sample_rate_code).ok()?],
                blocks,
            )
        };
        let channel_mode = bits.read(3)?;
        let lfe = bits.flag()?;
        let mut frame = Self {
            enhanced: true,
            frame_type,
            substream_id,
            frame_size,
            sample_rate,
            blocks,
            channel_mode,
            lfe,
            bit_rate: 8 * frame_size as u64 * u64::from(sample_rate) / (u64::from(blocks) * 256),
            channel_map: None,
            atmos: false,
        };
        // The rest is only needed for the channel map and the Atmos flag;
        // a frame cut short keeps what was read.
        let _ = frame.read_info(bits, sample_rate_code);
        Some(frame)
    }

    /// `ff_eac3_parse_header` from the bit stream id to the additional
    /// bit stream info.
    fn read_info(&mut self, bits: &mut BitReader<'_>, sample_rate_code: u32) -> Option<()> {
        let programs = if self.channel_mode == 0 { 2 } else { 1 };
        bits.skip(5)?; // bsid
        for _ in 0..programs {
            bits.skip(5)?; // dialog normalization
            if bits.flag()? {
                bits.skip(8)?;
            }
        }
        if self.frame_type == DEPENDENT && bits.flag()? {
            let map = bits.read(16)?;
            let mut layout = 0;
            for (index, bits_added) in CHANNEL_MAP.iter().enumerate() {
                if map & (1 << (15 - index)) != 0 {
                    layout |= bits_added;
                }
            }
            if layout.count_ones() > MAX_CHANNELS {
                return None;
            }
            self.channel_map = Some(map);
        }
        if bits.flag()? {
            self.skip_mixing_metadata(bits, programs)?;
        }
        if bits.flag()? {
            bits.skip(3 + 2)?; // bsmod, copyright, original
            if self.channel_mode == 2 {
                bits.skip(4)?;
            }
            if self.channel_mode >= 6 {
                bits.skip(2)?;
            }
            for _ in 0..programs {
                if bits.flag()? {
                    bits.skip(8)?;
                }
            }
            if sample_rate_code != 3 {
                bits.skip(1)?;
            }
        }
        if self.frame_type == INDEPENDENT && self.blocks != 6 {
            bits.skip(1)?; // converter synchronization
        }
        if self.frame_type == AC3_CONVERT && (self.blocks == 6 || bits.flag()?) {
            bits.skip(6)?;
        }
        if bits.flag()? {
            bits.skip(6 + 7)?; // length, then the first byte's high bits
            self.atmos = bits.flag()?;
        }
        Some(())
    }

    fn skip_mixing_metadata(&self, bits: &mut BitReader<'_>, programs: u32) -> Option<()> {
        if self.channel_mode > 2 {
            bits.skip(2)?;
            if self.channel_mode & 1 == 1 {
                bits.skip(6)?;
            }
            if self.channel_mode & 4 != 0 {
                bits.skip(6)?;
            }
        }
        if self.lfe && bits.flag()? {
            bits.skip(5)?;
        }
        if self.frame_type != INDEPENDENT {
            return Some(());
        }
        for _ in 0..programs {
            if bits.flag()? {
                bits.skip(6)?;
            }
        }
        if bits.flag()? {
            bits.skip(6)?;
        }
        match bits.read(2)? {
            1 => bits.skip(5)?,
            2 => bits.skip(12)?,
            3 => {
                let size = (usize::try_from(bits.read(5)?).ok()? + 2) << 3;
                bits.skip(size)?;
            }
            _ => {}
        }
        if self.channel_mode < 2 {
            for _ in 0..programs {
                if bits.flag()? {
                    bits.skip(8 + 6)?;
                }
            }
        }
        if bits.flag()? {
            for _ in 0..self.blocks {
                if self.blocks == 1 || bits.flag()? {
                    bits.skip(5)?;
                }
            }
        }
        Some(())
    }

    /// The layout of this frame alone.
    fn layout(&self) -> u64 {
        let mut layout = LAYOUTS[usize::try_from(self.channel_mode).unwrap_or(0) & 7];
        if self.lfe {
            layout |= channel_layout::LOW_FREQUENCY;
        }
        layout
    }
}

/// What the decoder reports after the first packet: an AC-3 frame, or an
/// E-AC-3 independent frame with the dependent frame that follows it in
/// the same packet (more channels; the rates add up). `None` when the
/// packet does not start with a frame the decoder takes.
#[must_use]
pub fn first_packet_params(packet: &[u8]) -> Option<AudioParams> {
    let first = Ac3Frame::parse(packet)?;
    // The decoder skips E-AC-3 substreams other than the first.
    if first.enhanced && first.substream_id != 0 {
        return None;
    }
    let mut layout = first.layout();
    let mut bit_rate = first.bit_rate;
    let mut atmos = first.atmos;
    if let Some(dependent) = packet
        .get(first.frame_size..)
        .and_then(Ac3Frame::parse)
        .filter(|next| {
            next.frame_type == DEPENDENT
                && next.blocks == first.blocks
                && next.sample_rate == first.sample_rate
        })
    {
        bit_rate += dependent.bit_rate;
        atmos |= dependent.atmos;
        if let Some(map) = dependent.channel_map {
            for (index, bits_added) in CHANNEL_MAP.iter().enumerate() {
                if map & (1 << (15 - index)) != 0 {
                    layout |= bits_added;
                }
            }
        }
    }
    Some(AudioParams {
        // Only E-AC-3 information carries the flag.
        profile: atmos.then(|| "Dolby Digital Plus + Dolby Atmos".to_owned()),
        channel_layout: Some(ChannelLayout::Native(layout)),
        bit_rate: Some(bit_rate),
        ..AudioParams::default()
    })
}

/// `ff_ac3_frame_size_tab` × 2, in bytes.
fn frame_size(code: usize, sample_rate_code: usize) -> usize {
    const WORDS_48K: [usize; 19] = [
        64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 640, 768, 896, 1024, 1152,
        1280,
    ];
    let words = WORDS_48K[code >> 1];
    let words = match sample_rate_code {
        // 44.1 kHz: 1393/1280 of the 48 kHz size, one more word for odd codes.
        1 => words * 1393 / 1280 + (code & 1),
        2 => words * 3 / 2,
        _ => words,
    };
    words * 2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bits (spaces ignored) padded to `size` bytes.
    fn frame(bits: &str, size: usize) -> Vec<u8> {
        let bits = bits.replace(' ', "");
        let mut bytes: Vec<u8> = bits
            .as_bytes()
            .chunks(8)
            .map(|chunk| {
                let byte = chunk
                    .iter()
                    .fold(0_u8, |byte, bit| (byte << 1) | u8::from(*bit == b'1'));
                byte << (8 - chunk.len())
            })
            .collect();
        bytes.resize(size, 0);
        bytes
    }

    #[test]
    fn eac3_with_a_dependent_frame_and_the_atmos_flag() {
        let sync = "0000101101110111";
        // Independent, substream 0, 512 bytes, 48 kHz, 6 blocks, 3/2 + LFE,
        // bsid 16, dialnorm, no compression; no mixing or informational
        // metadata; additional info of one byte with its low bit set.
        let independent = frame(
            &format!("{sync} 00 000 00011111111 00 11 111 1 10000 11111 0 0 0 1 000000 00000001"),
            512,
        );
        // Dependent, 2/0, channel map adding the back pair.
        let dependent = frame(
            &format!(
                "{sync} 01 000 00011111111 00 11 010 0 10000 11111 0 1 0000001000000000 0 0 0"
            ),
            512,
        );
        let mut packet = independent.clone();
        packet.extend(&dependent);
        let params = first_packet_params(&packet).expect("params");
        assert_eq!(
            params.channel_layout,
            Some(ChannelLayout::Native(
                channel_layout::FIVE_POINT_ONE
                    | channel_layout::BACK_LEFT
                    | channel_layout::BACK_RIGHT
            ))
        );
        assert_eq!(params.bit_rate, Some(256_000), "both frames' rates");
        assert_eq!(
            params.profile.as_deref(),
            Some("Dolby Digital Plus + Dolby Atmos")
        );
        let alone = first_packet_params(&independent).expect("params");
        assert_eq!(alone.bit_rate, Some(128_000));
        assert_eq!(
            alone.channel_layout,
            Some(ChannelLayout::Native(channel_layout::FIVE_POINT_ONE))
        );
    }

    #[test]
    fn frame_sizes_match_ffmpegs_table() {
        assert_eq!(frame_size(0, 0), 128, "64 words");
        assert_eq!(frame_size(1, 1), 140, "70 words at 44.1 kHz, odd code");
        assert_eq!(frame_size(37, 2), 3840, "1920 words at 32 kHz");
    }
}
