//! `AacConfig`: an MPEG-4 AudioSpecificConfig (`ff_mpeg4audio_get_config_gb`),
//! for the profile and channel layout the AAC decoder reports.

use crate::audio::audio_params::AudioParams;
use crate::audio::channel_layout;
use crate::audio::channel_layout::ChannelLayout;
use crate::bit_reader::BitReader;

/// Audio object types.
const SBR: u32 = 5;
const PS: u32 = 29;
const ER_BSAC: u32 = 22;
/// The sync extension's code.
const SYNC_EXTENSION: u32 = 0x2B7;

/// The fields of an AudioSpecificConfig the stream parameters need.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AacConfig {
    /// The core object type (under any SBR/PS signalling).
    pub object_type: u32,
    pub channel_config: u32,
    /// SBR signalled explicitly (object type 5/29, or a sync extension).
    pub explicit_sbr: bool,
}

impl AacConfig {
    /// Parses a config; `None` when too short or with an invalid channel
    /// configuration.
    #[must_use]
    pub fn parse(data: &[u8]) -> Option<Self> {
        let mut bits = BitReader::new(data);
        let mut object_type = object_type(&mut bits)?;
        let core_rate = sample_rate(&mut bits)?;
        let channel_config = bits.read(4)?;
        if channel_config > 14 {
            return None;
        }
        let explicit_sbr = if object_type == SBR || object_type == PS {
            sample_rate(&mut bits)?;
            object_type = self::object_type(&mut bits)?;
            if object_type == ER_BSAC {
                bits.skip(4)?;
            }
            true
        } else {
            sync_extension_sbr(&mut bits, core_rate)
        };
        Some(Self {
            object_type,
            channel_config,
            explicit_sbr,
        })
    }

    /// What the decoder reports after its first frame: profile from the
    /// object type (HE-AAC when SBR is signalled; SBR found only in the
    /// frames is not seen here) and the layout of the channel
    /// configuration (a program config element leaves the container's).
    #[must_use]
    pub fn params(&self) -> AudioParams {
        let profile = if self.explicit_sbr {
            "HE-AAC".to_owned()
        } else {
            profile_name(self.object_type)
        };
        AudioParams {
            profile: Some(profile),
            channel_layout: channel_config_layout(self.channel_config).map(ChannelLayout::Native),
            ..AudioParams::default()
        }
    }
}

/// `get_object_type`: 5 bits, 31 escaping to 32 + 6 more.
fn object_type(bits: &mut BitReader<'_>) -> Option<u32> {
    let value = bits.read(5)?;
    if value == 31 {
        Some(32 + bits.read(6)?)
    } else {
        Some(value)
    }
}

/// `ff_mpeg4audio_sample_rates`.
const SAMPLE_RATES: [u32; 13] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
    7_350,
];

/// `get_sample_rate`: an index, 15 escaping to 24 explicit bits; reserved
/// indexes give 0.
fn sample_rate(bits: &mut BitReader<'_>) -> Option<u32> {
    let index = bits.read(4)?;
    if index == 15 {
        return bits.read(24);
    }
    Some(
        usize::try_from(index)
            .ok()
            .and_then(|index| SAMPLE_RATES.get(index))
            .copied()
            .unwrap_or(0),
    )
}

/// A backward-compatible sync extension signalling SBR at another sample
/// rate than the core's. ffmpeg scans for it bit by bit after the core
/// fields.
fn sync_extension_sbr(bits: &mut BitReader<'_>, core_rate: u32) -> bool {
    let mut scan = || -> Option<bool> {
        while bits.left() > 15 {
            let mut ahead = bits.clone();
            if ahead.read(11)? == SYNC_EXTENSION {
                bits.skip(11)?;
                if object_type(bits)? != SBR || !bits.flag()? {
                    return Some(false);
                }
                return Some(sample_rate(bits)? != core_rate);
            }
            bits.skip(1)?;
        }
        Some(false)
    };
    scan().unwrap_or(false)
}

/// `ff_aac_profiles`: the decoder reports object type − 1.
fn profile_name(object_type: u32) -> String {
    match object_type {
        1 => "Main".to_owned(),
        2 => "LC".to_owned(),
        3 => "SSR".to_owned(),
        4 => "LTP".to_owned(),
        5 => "HE-AAC".to_owned(),
        23 => "LD".to_owned(),
        29 => "HE-AACv2".to_owned(),
        39 => "ELD".to_owned(),
        42 => "xHE-AAC".to_owned(),
        other => (i64::from(other) - 1).to_string(),
    }
}

/// The decoder's layout for a channel configuration.
fn channel_config_layout(config: u32) -> Option<u64> {
    Some(match config {
        1 => channel_layout::MONO,
        2 => channel_layout::STEREO,
        3 => channel_layout::SURROUND,
        4 => channel_layout::FOUR_POINT_ZERO,
        5 => channel_layout::FIVE_POINT_ZERO_BACK,
        6 => channel_layout::FIVE_POINT_ONE_BACK,
        7 => channel_layout::SEVEN_POINT_ONE_WIDE_BACK,
        11 => channel_layout::SIX_POINT_ONE_BACK,
        12 => channel_layout::SEVEN_POINT_ONE,
        14 => channel_layout::FIVE_POINT_ONE_POINT_TWO_BACK,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_and_explicit_sbr_configs() {
        // LC, 48 kHz (index 3), stereo.
        let lc = AacConfig::parse(&[0x11, 0x90]).expect("config");
        assert_eq!(lc.params().profile.as_deref(), Some("LC"));
        assert_eq!(
            lc.params().channel_layout,
            Some(ChannelLayout::Native(channel_layout::STEREO))
        );
        // SBR (5), 24 kHz core (6), stereo, extension 48 kHz (3), LC.
        let he = AacConfig::parse(&[0x2B, 0x11, 0x88, 0x00]).expect("config");
        assert!(he.explicit_sbr, "SBR object type");
        assert_eq!(he.params().profile.as_deref(), Some("HE-AAC"));
        assert_eq!(profile_name(4), "LTP");
        // LC at 24 kHz, stereo, GA bits, then a sync extension: SBR at
        // 48 kHz (index 3), or at the core rate (24 kHz, index 6: no SBR).
        let with_sync = |index: u8| {
            let bits: u64 = (2 << 59)
                | (6 << 55)
                | (2 << 51)
                | (0x2B7 << 37)
                | (5 << 32)
                | (1 << 31)
                | (u64::from(index) << 27);
            bits.to_be_bytes()
        };
        assert!(
            AacConfig::parse(&with_sync(3))
                .expect("config")
                .explicit_sbr
        );
        assert!(
            !AacConfig::parse(&with_sync(6))
                .expect("config")
                .explicit_sbr,
            "same rate"
        );
    }
}
