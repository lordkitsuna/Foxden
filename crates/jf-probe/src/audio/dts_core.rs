//! `DtsCore`: a DTS core frame header (`ff_dca_parse_core_frame_header`),
//! for what the decoder reports about a core-only stream: profile "DTS",
//! the core's layout and bit rate. Streams with core extensions (DTS-ES,
//! 96/24) or an extension substream (DTS-HD HRA/MA, DTS:X, Express) are
//! left to ffprobe: their profile and layout come from deep inside the
//! extension data.

use crate::ProbeError;
use crate::audio::audio_params::AudioParams;
use crate::audio::channel_layout;
use crate::audio::channel_layout::ChannelLayout;
use crate::bit_reader::BitReader;

/// `DCA_SYNCWORD_CORE_BE`, `DCA_SYNCWORD_SUBSTREAM`.
const CORE_SYNC: u32 = 0x7FFE_8001;
const SUBSTREAM_SYNC: u32 = 0x6458_2025;
/// `ff_dca_bit_rates`; the last three codes mean open, variable and
/// lossless.
const BIT_RATES: [u32; 32] = [
    32_000, 56_000, 64_000, 96_000, 112_000, 128_000, 192_000, 224_000, 256_000, 320_000, 384_000,
    448_000, 512_000, 576_000, 640_000, 768_000, 960_000, 1_024_000, 1_152_000, 1_280_000,
    1_344_000, 1_408_000, 1_411_200, 1_472_000, 1_536_000, 1_920_000, 2_048_000, 3_072_000,
    3_840_000, 1, 2, 3,
];

/// `audio_mode_ch_mask` converted to channels (`dca2wav_norm`): the
/// core's speakers by audio mode; surrounds are side channels.
const AUDIO_MODE_LAYOUTS: [u64; 10] = [
    channel_layout::MONO,
    channel_layout::STEREO,
    channel_layout::STEREO,
    channel_layout::STEREO,
    channel_layout::STEREO,
    channel_layout::SURROUND,
    channel_layout::TWO_ONE,
    channel_layout::FOUR_POINT_ZERO,
    channel_layout::TWO_TWO,
    channel_layout::FIVE_POINT_ZERO,
];

/// The fields of a core frame header the stream parameters need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtsCore {
    pub frame_size: usize,
    pub bit_rate: u32,
    pub audio_mode: u32,
    pub lfe: bool,
    /// Core extensions (XCH, X96, XXCH) announced in the header.
    pub extension_present: bool,
}

impl DtsCore {
    /// Parses the core frame at the start of `data` (big-endian, 16-bit
    /// words).
    #[must_use]
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut bits = BitReader::new(data);
        if bits.read(32)? != CORE_SYNC {
            return None;
        }
        bits.skip(1)?; // normal frame
        if bits.read(5)? + 1 != 32 {
            return None; // deficit samples
        }
        bits.skip(1)?; // CRC present
        if (bits.read(7)? + 1) & 7 != 0 {
            return None; // PCM blocks
        }
        let frame_size = usize::try_from(bits.read(14)?).ok()? + 1;
        if frame_size < 96 {
            return None;
        }
        let audio_mode = bits.read(6)?;
        if audio_mode >= 16 {
            return None;
        }
        bits.skip(4)?; // sample rate
        let rate_code = usize::try_from(bits.read(5)?).ok()?;
        if bits.flag()? {
            return None; // reserved
        }
        bits.skip(4)?; // DRC, time stamp, auxiliary data, HDCD
        bits.skip(3)?; // extension audio type
        let extension_present = bits.flag()?;
        bits.skip(1)?; // sync word insertion
        let lfe = match bits.read(2)? {
            0 => false,
            3 => return None,
            _ => true,
        };
        Some(Self {
            frame_size,
            bit_rate: BIT_RATES[rate_code],
            audio_mode,
            lfe,
            extension_present,
        })
    }
}

/// What the decoder reports after the first packet of a core-only
/// stream: profile "DTS", the core layout and its bit rate (when the code
/// is a rate). `Ok(None)` when the packet holds no core frame.
///
/// # Errors
/// [`ProbeError::Unsupported`] for core extensions or an extension
/// substream (after the core, or alone): ffprobe reports those.
pub fn first_packet_params(packet: &[u8]) -> Result<Option<AudioParams>, ProbeError> {
    let starts_with = |at: usize, sync: u32| {
        packet
            .get(at..at + 4)
            .is_some_and(|word| u32::from_be_bytes([word[0], word[1], word[2], word[3]]) == sync)
    };
    if starts_with(0, SUBSTREAM_SYNC) {
        return Err(ProbeError::Unsupported("DTS extension substream"));
    }
    let Some(core) = DtsCore::parse(packet) else {
        return Ok(None);
    };
    // ffmpeg looks for the substream at the core size rounded up to 4.
    if core.extension_present || starts_with(core.frame_size.next_multiple_of(4), SUBSTREAM_SYNC) {
        return Err(ProbeError::Unsupported("DTS extensions"));
    }
    let mode = usize::try_from(core.audio_mode).unwrap_or(usize::MAX);
    let Some(&mode_layout) = AUDIO_MODE_LAYOUTS.get(mode) else {
        return Err(ProbeError::Unsupported("DTS user-defined audio mode"));
    };
    let layout = if core.lfe {
        mode_layout | channel_layout::LOW_FREQUENCY
    } else {
        mode_layout
    };
    Ok(Some(AudioParams {
        profile: Some("DTS".to_owned()),
        channel_layout: Some(ChannelLayout::Native(layout)),
        bit_rate: (core.bit_rate > 3).then_some(u64::from(core.bit_rate)),
        ..AudioParams::default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_rate_unless_a_substream_follows() {
        // Sync, normal frame, 32 deficit samples, no CRC, 16 PCM blocks,
        // 1024 bytes, 3/2 mode, 48 kHz, rate code 15 (768 kbit/s).
        let header: u64 = (1 << 63)
            | (31 << 58)
            | (15 << 50)
            | (1023 << 36)
            | (9 << 30)
            | (13 << 26)
            | (15 << 21);
        let mut packet = CORE_SYNC.to_be_bytes().to_vec();
        packet.extend(header.to_be_bytes());
        packet.resize(1024, 0);
        let core = first_packet_params(&packet).expect("core").expect("params");
        assert_eq!(core.bit_rate, Some(768_000));
        assert_eq!(core.profile.as_deref(), Some("DTS"));
        assert_eq!(
            core.channel_layout
                .and_then(ChannelLayout::describe)
                .as_deref(),
            Some("5.0(side)")
        );
        packet.extend(SUBSTREAM_SYNC.to_be_bytes());
        assert!(
            matches!(
                first_packet_params(&packet),
                Err(ProbeError::Unsupported(_))
            ),
            "DTS-HD goes to ffprobe"
        );
    }

    #[test]
    fn lfe_and_core_extensions() {
        let header: u64 = (1 << 63)
            | (31 << 58)
            | (15 << 50)
            | (1023 << 36)
            | (9 << 30)
            | (13 << 26)
            | (15 << 21);
        let packet = |extra: u64| {
            let mut packet = CORE_SYNC.to_be_bytes().to_vec();
            packet.extend((header | extra).to_be_bytes());
            packet.resize(1024, 0);
            packet
        };
        let lfe = first_packet_params(&packet(1 << 9))
            .expect("core")
            .expect("params");
        assert_eq!(
            lfe.channel_layout
                .and_then(ChannelLayout::describe)
                .as_deref(),
            Some("5.1(side)")
        );
        assert!(
            matches!(
                first_packet_params(&packet(1 << 12)),
                Err(ProbeError::Unsupported(_))
            ),
            "XCH/X96/XXCH go to ffprobe"
        );
    }
}
