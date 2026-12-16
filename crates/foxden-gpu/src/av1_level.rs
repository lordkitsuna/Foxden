//! The AV1 level (Annex A.3, Main tier) an encode needs.

use crate::encode_settings::EncodeSettings;

/// One row of table A.3's level limits: `seq_level_idx` (4 times the
/// major level less 2, plus the minor) and its limits (luma samples per
/// picture, width and height, frame headers and luma samples shown per
/// second, Main tier bitrate in 1000 bit/s for the Main profile).
struct LevelLimits {
    seq_level_idx: u8,
    picture_size: u64,
    width: u64,
    height: u64,
    header_rate: u64,
    display_rate: u64,
    bitrate: u64,
}

const fn level(
    seq_level_idx: u8,
    picture_size: u64,
    (width, height): (u64, u64),
    (header_rate, display_rate): (u64, u64),
    bitrate: u64,
) -> LevelLimits {
    LevelLimits {
        seq_level_idx,
        picture_size,
        width,
        height,
        header_rate,
        display_rate,
        bitrate,
    }
}

const LEVELS: [LevelLimits; 14] = [
    level(0, 147_456, (2048, 1152), (150, 4_423_680), 1_500),
    level(1, 278_784, (2816, 1584), (150, 8_363_520), 3_000),
    level(4, 665_856, (4352, 2448), (150, 19_975_680), 6_000),
    level(5, 1_065_024, (5504, 3096), (150, 31_950_720), 10_000),
    level(8, 2_359_296, (6144, 3456), (300, 70_778_880), 12_000),
    level(9, 2_359_296, (6144, 3456), (300, 141_557_760), 20_000),
    level(12, 8_912_896, (8192, 4352), (300, 267_386_880), 30_000),
    level(13, 8_912_896, (8192, 4352), (300, 534_773_760), 40_000),
    level(14, 8_912_896, (8192, 4352), (300, 1_069_547_520), 60_000),
    level(15, 8_912_896, (8192, 4352), (300, 1_069_547_520), 60_000),
    level(16, 35_651_584, (16_384, 8704), (300, 1_069_547_520), 60_000),
    level(
        17,
        35_651_584,
        (16_384, 8704),
        (300, 2_139_095_040),
        100_000,
    ),
    level(
        18,
        35_651_584,
        (16_384, 8704),
        (300, 4_278_190_080),
        160_000,
    ),
    level(
        19,
        35_651_584,
        (16_384, 8704),
        (300, 4_278_190_080),
        160_000,
    ),
];

/// The lowest Main tier `seq_level_idx` whose limits hold `settings`'
/// pictures (every one shown, one frame header each) at its frame rate
/// and bitrate, or `None`
/// when even level 6.3 does not.
pub(crate) fn seq_level_idx(settings: &EncodeSettings) -> Option<u8> {
    let (width, height) = (u64::from(settings.width), u64::from(settings.height));
    let picture_size = width * height;
    let numerator = u64::from(settings.frame_rate.numerator);
    let denominator = u64::from(settings.frame_rate.denominator.max(1));
    let display_rate = (picture_size * numerator).div_ceil(denominator);
    // One frame header per shown frame.
    let header_rate = numerator.div_ceil(denominator);
    for limits in &LEVELS {
        let fits_rate = settings
            .peak_bitrate()
            .is_none_or(|bitrate| bitrate <= limits.bitrate * 1_000);
        if picture_size <= limits.picture_size
            && width <= limits.width
            && height <= limits.height
            && header_rate <= limits.header_rate
            && display_rate <= limits.display_rate
            && fits_rate
        {
            return Some(limits.seq_level_idx);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::seq_level_idx;
    use crate::encode_settings::EncodeSettings;
    use crate::encode_settings::FrameRate;
    use crate::encode_settings::RateControl;

    fn settings(width: u32, height: u32, fps: u32, bits_per_second: u64) -> EncodeSettings {
        EncodeSettings {
            width,
            height,
            frame_rate: FrameRate {
                numerator: fps,
                denominator: 1,
            },
            rate_control: RateControl::ConstantBitrate { bits_per_second },
            ..EncodeSettings::default()
        }
    }

    #[test]
    fn levels_follow_table_a3() {
        let cases = [
            // 1080p30: level 4.0; at 60: 4.1.
            (settings(1920, 1080, 30, 8_000_000), Some(8)),
            (settings(1920, 1080, 60, 8_000_000), Some(9)),
            // 15 Mbit/s is past level 4.0's 12 Mbit/s.
            (settings(1920, 1080, 30, 15_000_000), Some(9)),
            // 720p30: 3.1.
            (settings(1280, 720, 30, 4_000_000), Some(5)),
            // 2160p60: 5.1.
            (settings(3840, 2160, 60, 20_000_000), Some(13)),
            (settings(320, 240, 30, 1_000_000), Some(0)),
            // 240 small frames a second: past 3.1's 150 headers.
            (settings(320, 240, 240, 1_000_000), Some(8)),
            (settings(16_384, 16_384, 30, 1_000_000), None),
        ];
        for (settings, expected) in cases {
            assert_eq!(
                seq_level_idx(&settings),
                expected,
                "{}x{} at {:?}",
                settings.width,
                settings.height,
                settings.frame_rate
            );
        }
    }
}
