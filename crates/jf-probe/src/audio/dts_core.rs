//! `DtsCore`: a DTS core frame header (`ff_dca_parse_core_frame_header`),
//! for the bit rate the decoder reports. Profiles and layouts (core
//! extensions, the extension substream) are P5.4f.

use crate::audio::audio_params::AudioParams;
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

/// The fields of a core frame header the bit rate needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DtsCore {
    pub frame_size: usize,
    pub bit_rate: u32,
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
        bits.skip(6 + 4)?; // audio mode, sample rate
        let rate_code = usize::try_from(bits.read(5)?).ok()?;
        Some(Self {
            frame_size,
            bit_rate: BIT_RATES[rate_code],
        })
    }
}

/// The decoder's bit rate after the first packet: the core's, unless an
/// extension substream follows it (DTS-HD) or the code is not a rate.
#[must_use]
pub fn first_packet_params(packet: &[u8]) -> Option<AudioParams> {
    let core = DtsCore::parse(packet)?;
    let substream = packet
        .get(core.frame_size..core.frame_size + 4)
        .is_some_and(|sync| {
            u32::from_be_bytes([sync[0], sync[1], sync[2], sync[3]]) == SUBSTREAM_SYNC
        });
    Some(AudioParams {
        bit_rate: (core.bit_rate > 3 && !substream).then_some(u64::from(core.bit_rate)),
        ..AudioParams::default()
    })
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
        let core = first_packet_params(&packet).expect("core");
        assert_eq!(core.bit_rate, Some(768_000));
        packet.extend(SUBSTREAM_SYNC.to_be_bytes());
        let hd = first_packet_params(&packet).expect("core");
        assert_eq!(hd.bit_rate, None, "DTS-HD: no core rate");
    }
}
