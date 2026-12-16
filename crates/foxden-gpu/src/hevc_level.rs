//! The HEVC level (table A.8, Main tier) an encode needs.

use crate::encode_settings::EncodeSettings;

/// One row of table A.8: `general_level_idc` (thirty times the level)
/// and its limits (luma samples per picture and per second, Main tier
/// bitrate in 1000 bit/s).
struct LevelLimits {
    level_idc: u8,
    picture_size: u64,
    sample_rate: u64,
    bitrate: u64,
}

const fn level(level_idc: u8, picture_size: u64, sample_rate: u64, bitrate: u64) -> LevelLimits {
    LevelLimits {
        level_idc,
        picture_size,
        sample_rate,
        bitrate,
    }
}

const LEVELS: [LevelLimits; 13] = [
    level(30, 36_864, 552_960, 128),
    level(60, 122_880, 3_686_400, 1_500),
    level(63, 245_760, 7_372_800, 3_000),
    level(90, 552_960, 16_588_800, 6_000),
    level(93, 983_040, 33_177_600, 10_000),
    level(120, 2_228_224, 66_846_720, 12_000),
    level(123, 2_228_224, 133_693_440, 20_000),
    level(150, 8_912_896, 267_386_880, 25_000),
    level(153, 8_912_896, 534_773_760, 40_000),
    level(156, 8_912_896, 1_069_547_520, 60_000),
    level(180, 35_651_584, 1_069_547_520, 60_000),
    level(183, 35_651_584, 2_139_095_040, 120_000),
    level(186, 35_651_584, 4_278_190_080, 240_000),
];

/// The lowest Main tier `general_level_idc` whose limits hold pictures
/// coded at `width` by `height` luma samples at `settings`' frame rate
/// and bitrate (Main's VCL bitrate factor 1000, as for H.264), or `None` when even level
/// 6.2 does not.
pub(crate) fn level_idc(settings: &EncodeSettings, width: u32, height: u32) -> Option<u8> {
    let picture_size = u64::from(width) * u64::from(height);
    let numerator = u64::from(settings.frame_rate.numerator);
    let denominator = u64::from(settings.frame_rate.denominator.max(1));
    let sample_rate = (picture_size * numerator).div_ceil(denominator);
    for limits in &LEVELS {
        // Each side at most sqrt(8 * MaxLumaPs) (A.4.1).
        let side_limit = 8 * limits.picture_size;
        let fits_sides =
            u64::from(width).pow(2) <= side_limit && u64::from(height).pow(2) <= side_limit;
        let fits_rate = settings
            .peak_bitrate()
            .is_none_or(|bitrate| bitrate <= limits.bitrate * 1_000);
        if picture_size <= limits.picture_size
            && sample_rate <= limits.sample_rate
            && fits_sides
            && fits_rate
        {
            return Some(limits.level_idc);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::level_idc;
    use crate::encode_settings::EncodeSettings;
    use crate::encode_settings::FrameRate;
    use crate::encode_settings::RateControl;

    fn settings(frames_per_second: u32, bits_per_second: u64) -> EncodeSettings {
        EncodeSettings {
            frame_rate: FrameRate {
                numerator: frames_per_second,
                denominator: 1,
            },
            rate_control: RateControl::ConstantBitrate { bits_per_second },
            ..EncodeSettings::default()
        }
    }

    #[test]
    fn levels_follow_size_rate_and_bitrate() {
        let cases = [
            // 1080p (coded 1920x1088) at 30: level 4; at 60: 4.1.
            (settings(30, 8_000_000), 1920, 1088, Some(120)),
            (settings(60, 8_000_000), 1920, 1088, Some(123)),
            // 15 Mbit/s is past level 4's Main tier (12 Mbit/s).
            (settings(30, 15_000_000), 1920, 1088, Some(123)),
            // 2160p at 60: 5.1.
            (settings(60, 20_000_000), 3840, 2160, Some(153)),
            (settings(30, 1_000_000), 320, 240, Some(60)),
            // 2 Mbit/s is past level 2's 1.5 Mbit/s.
            (settings(30, 2_000_000), 320, 240, Some(63)),
            (settings(30, 2_000_000), 16_384, 16_384, None),
        ];
        for (settings, width, height, expected) in cases {
            assert_eq!(
                level_idc(&settings, width, height),
                expected,
                "{width}x{height} at {:?}",
                settings.frame_rate
            );
        }
    }
}
