//! `MlpMajorSync`: the major sync header that starts a TrueHD or MLP
//! access unit (`ff_mlp_read_major_sync`), for the layout, depth and Atmos
//! profile the decoder reports (`read_major_sync` in `mlpdec.c`).

use crate::audio::audio_params::AudioParams;
use crate::audio::channel_layout;
use crate::audio::channel_layout::ChannelLayout;
use crate::bit_reader::BitReader;

/// Sync words: the shared prefix, and the TrueHD and MLP stream types.
const SYNC_PREFIX: u32 = 0xF8_726F;
const TRUEHD: u32 = 0xBA;
const MLP: u32 = 0xBB;
/// Bytes of the access unit header before a major sync.
const ACCESS_UNIT_HEADER: usize = 4;
/// `mlp_quants`: bits per sample by code.
const MLP_QUANTS: [u32; 16] = [16, 20, 24, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
/// `mlp_layout` by channel arrangement (the rest are invalid).
const MLP_LAYOUTS: [u64; 21] = [
    channel_layout::MONO,
    channel_layout::STEREO,
    channel_layout::TWO_ONE,
    channel_layout::QUAD,
    channel_layout::STEREO | channel_layout::LOW_FREQUENCY,
    channel_layout::TWO_ONE | channel_layout::LOW_FREQUENCY,
    channel_layout::QUAD | channel_layout::LOW_FREQUENCY,
    channel_layout::SURROUND,
    channel_layout::FOUR_POINT_ZERO,
    channel_layout::FIVE_POINT_ZERO_BACK,
    channel_layout::SURROUND | channel_layout::LOW_FREQUENCY,
    channel_layout::FOUR_POINT_ZERO | channel_layout::LOW_FREQUENCY,
    channel_layout::FIVE_POINT_ONE_BACK,
    channel_layout::FOUR_POINT_ZERO,
    channel_layout::FIVE_POINT_ZERO_BACK,
    channel_layout::SURROUND | channel_layout::LOW_FREQUENCY,
    channel_layout::FOUR_POINT_ZERO | channel_layout::LOW_FREQUENCY,
    channel_layout::FIVE_POINT_ONE_BACK,
    channel_layout::QUAD | channel_layout::LOW_FREQUENCY,
    channel_layout::FIVE_POINT_ZERO_BACK,
    channel_layout::FIVE_POINT_ONE_BACK,
];
/// `thd_layout`: what each TrueHD channel-map bit adds.
const TRUEHD_MAP: [u64; 13] = [
    channel_layout::STEREO,
    channel_layout::FRONT_CENTER,
    channel_layout::LOW_FREQUENCY,
    channel_layout::SIDE_LEFT | channel_layout::SIDE_RIGHT,
    channel_layout::TOP_FRONT_LEFT | channel_layout::TOP_FRONT_RIGHT,
    channel_layout::FRONT_LEFT_OF_CENTER | channel_layout::FRONT_RIGHT_OF_CENTER,
    channel_layout::BACK_LEFT | channel_layout::BACK_RIGHT,
    channel_layout::BACK_CENTER,
    channel_layout::TOP_CENTER,
    channel_layout::SURROUND_DIRECT_LEFT | channel_layout::SURROUND_DIRECT_RIGHT,
    channel_layout::WIDE_LEFT | channel_layout::WIDE_RIGHT,
    channel_layout::TOP_FRONT_CENTER,
    channel_layout::LOW_FREQUENCY_2,
];

/// The major sync fields the stream parameters need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MlpMajorSync {
    pub truehd: bool,
    /// Group 1 sample rate (0 when the code is invalid).
    pub sample_rate: u32,
    /// Bits per sample of channel group 1 (24 for TrueHD).
    pub bits: u32,
    /// MLP: the arrangement's layout. TrueHD: the 2/6- and 8-channel
    /// presentations' layouts.
    pub layout_mlp: u64,
    pub layout_stream1: u64,
    pub layout_stream2: u64,
    pub substreams: u32,
    pub substream_info: u32,
}

impl MlpMajorSync {
    /// Parses the major sync after the access unit header at the start of
    /// `packet`; `None` without one (or with values the decoder rejects).
    #[must_use]
    pub fn parse(packet: &[u8]) -> Option<Self> {
        let mut bits = BitReader::new(packet.get(ACCESS_UNIT_HEADER..)?);
        if bits.read(24)? != SYNC_PREFIX {
            return None;
        }
        let stream_type = bits.read(8)?;
        let mut sync = Self {
            truehd: stream_type == TRUEHD,
            sample_rate: 0,
            bits: 24,
            layout_mlp: 0,
            layout_stream1: 0,
            layout_stream2: 0,
            substreams: 0,
            substream_info: 0,
        };
        match stream_type {
            MLP => {
                sync.bits = MLP_QUANTS[usize::try_from(bits.read(4)?).ok()?];
                bits.skip(4)?; // group 2 bits
                sync.sample_rate = sample_rate(bits.read(4)?);
                bits.skip(4 + 11)?; // group 2 rate
                let arrangement = usize::try_from(bits.read(5)?).ok()?;
                sync.layout_mlp = *MLP_LAYOUTS.get(arrangement)?;
            }
            TRUEHD => {
                sync.sample_rate = sample_rate(bits.read(4)?);
                bits.skip(4 + 2 + 2)?; // reserved, modifiers
                sync.layout_stream1 = truehd_layout(bits.read(5)?);
                bits.skip(2)?; // modifier
                sync.layout_stream2 = truehd_layout(bits.read(13)?);
            }
            _ => return None,
        }
        bits.skip(48 + 1 + 15)?; // signature, flags, VBR, peak rate
        sync.substreams = bits.read(4)?;
        bits.skip(2 + 2)?;
        sync.substream_info = bits.read(8)?;
        (sync.bits > 0 && sync.substreams > 0).then_some(sync)
    }

    /// The layout of the substream the decoder outputs (the third at most;
    /// a fourth carries Atmos objects), for a container that declares
    /// `channels` (`read_major_sync` in `mlpdec.c`).
    fn layout(&self, channels: u32) -> u64 {
        let mut masks = [0_u64; 3];
        let second = usize::from(self.substreams > 1);
        if self.substreams > 1 {
            masks[0] = channel_layout::STEREO;
        }
        if self.truehd {
            masks[1] = self.layout_stream1;
            let count1 = self.layout_stream1.count_ones();
            let count2 = self.layout_stream2.count_ones();
            if count1 == 2 && count2 == 2 && channels == 2 {
                masks[0] = channel_layout::STEREO;
            }
            if self.substreams == 1 && count1 == 1 && count2 == 1 && channels == 1 {
                masks[0] = channel_layout::MONO;
            }
            if self.substreams > 2 {
                masks[2] = if self.layout_stream2 == 0 {
                    self.layout_stream1
                } else {
                    self.layout_stream2
                };
            }
            if channels > 2 {
                if self.substreams > 2 {
                    masks[1] = self.layout_stream1;
                } else {
                    masks[second] = self.layout_stream2;
                }
            }
        } else {
            masks[second] = self.layout_mlp;
        }
        let decoded = usize::try_from(self.substreams.saturating_sub(1).min(2)).unwrap_or(0);
        masks[decoded]
    }
}

/// `mlp_samplerate`.
fn sample_rate(code: u32) -> u32 {
    if code == 0xF {
        return 0;
    }
    let base = if code & 8 == 0 { 48_000 } else { 44_100 };
    base << (code & 7)
}

/// `truehd_layout`.
fn truehd_layout(map: u32) -> u64 {
    let mut layout = 0;
    for (bit, added) in TRUEHD_MAP.iter().enumerate() {
        if map & (1 << bit) != 0 {
            layout |= added;
        }
    }
    layout
}

/// What the decoder reports after the first access unit: the layout of
/// the substream it decodes (the container's when that has none), depth,
/// and "Dolby TrueHD + Dolby Atmos" for a fourth substream flagged as a
/// spatial presentation.
#[must_use]
pub fn first_packet_params(packet: &[u8], channels: u32) -> Option<AudioParams> {
    let sync = MlpMajorSync::parse(packet)?;
    let atmos = sync.truehd && sync.substreams == 4 && sync.substream_info >> 7 == 1;
    let layout = sync.layout(channels);
    Some(AudioParams {
        profile: atmos.then(|| "Dolby TrueHD + Dolby Atmos".to_owned()),
        channel_layout: (layout != 0).then_some(ChannelLayout::Native(layout)),
        bits_per_raw_sample: Some(sync.bits),
        sample_rate: Some(sync.sample_rate),
        ..AudioParams::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An access unit header and a TrueHD major sync: stream 1 and 2
    /// channel maps, substream count and info.
    fn truehd(map1: u32, map2: u32, substreams: u32, info: u32) -> Vec<u8> {
        let fields: [(u64, u32); 11] = [
            (0xF8_726F, 24),
            (u64::from(TRUEHD), 8),
            (0, 12), // rate, reserved, modifiers
            (u64::from(map1), 5),
            (0, 2),
            (u64::from(map2), 13),
            (0, 48),
            (0, 1 + 15),
            (u64::from(substreams), 4),
            (0, 4),
            (u64::from(info), 8),
        ];
        let mut bits = Vec::new();
        for (value, width) in fields {
            for bit in (0..width).rev() {
                bits.push((value >> bit) & 1 == 1);
            }
        }
        let mut packet = vec![0_u8; ACCESS_UNIT_HEADER];
        for byte in bits.chunks(8) {
            let mut value = 0_u8;
            for (index, &bit) in byte.iter().enumerate() {
                value |= u8::from(bit) << (7 - index);
            }
            packet.push(value);
        }
        packet
    }

    #[test]
    fn truehd_layouts_and_atmos() {
        // Stream 1: L/R + C + LFE + side pair (5.1(side)); stream 2 adds the
        // back pair (7.1); 7.1 decoder output from the third substream.
        let five_one = 0b1111;
        let seven_one = 0b100_1111;
        let atmos = first_packet_params(&truehd(five_one, seven_one, 4, 0x80), 8).expect("params");
        assert_eq!(atmos.profile.as_deref(), Some("Dolby TrueHD + Dolby Atmos"));
        assert_eq!(
            atmos
                .channel_layout
                .and_then(ChannelLayout::describe)
                .as_deref(),
            Some("7.1")
        );
        assert_eq!(atmos.bits_per_raw_sample, Some(24));
        let plain = first_packet_params(&truehd(0b11, five_one, 2, 0), 6).expect("params");
        assert_eq!(plain.profile, None);
        assert_eq!(
            plain
                .channel_layout
                .and_then(ChannelLayout::describe)
                .as_deref(),
            Some("5.1(side)")
        );
    }
}
