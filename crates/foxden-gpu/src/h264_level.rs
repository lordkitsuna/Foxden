//! The H.264 level (table A-1, High profile) an encode needs.

use crate::encode_settings::EncodeSettings;
use crate::encode_settings::MacroblockSize;

/// One row of table A-1: `level_idc` and its limits (macroblocks per
/// second and per frame, the VCL bitrate in 1000 bit/s for the Baseline,
/// Main and Extended profiles).
struct LevelLimits {
    level_idc: u8,
    macroblocks_per_second: u64,
    frame_size: u64,
    bitrate: u64,
}

const fn level(
    level_idc: u8,
    macroblocks_per_second: u64,
    frame_size: u64,
    bitrate: u64,
) -> LevelLimits {
    LevelLimits {
        level_idc,
        macroblocks_per_second,
        frame_size,
        bitrate,
    }
}

const LEVELS: [LevelLimits; 16] = [
    level(10, 1_485, 99, 64),
    level(11, 3_000, 396, 192),
    level(12, 6_000, 396, 384),
    level(13, 11_880, 396, 768),
    level(20, 11_880, 396, 2_000),
    level(21, 19_800, 792, 4_000),
    level(22, 20_250, 1_620, 4_000),
    level(30, 40_500, 1_620, 10_000),
    level(31, 108_000, 3_600, 14_000),
    level(32, 216_000, 5_120, 20_000),
    level(40, 245_760, 8_192, 20_000),
    level(41, 245_760, 8_192, 50_000),
    level(42, 522_240, 8_704, 50_000),
    level(50, 589_824, 22_080, 135_000),
    level(51, 983_040, 36_864, 240_000),
    level(52, 2_073_600, 36_864, 240_000),
];

/// The lowest High profile `level_idc` whose limits hold `settings`' size,
/// frame rate and bitrate (High's VCL bitrate factor 1.25), or `None`
/// when even level 5.2 does not.
pub(crate) fn level_idc(settings: &EncodeSettings) -> Option<u8> {
    let MacroblockSize {
        columns: width,
        rows: height,
    } = settings.macroblocks();
    let frame_size = u64::from(width) * u64::from(height);
    let numerator = u64::from(settings.frame_rate.numerator);
    let denominator = u64::from(settings.frame_rate.denominator.max(1));
    let per_second = (frame_size * numerator).div_ceil(denominator);
    for limits in &LEVELS {
        // Each side at most sqrt(8 * MaxFS) macroblocks (A.3.1 f, g).
        let side_limit = 8 * limits.frame_size;
        let fits_sides =
            u64::from(width).pow(2) <= side_limit && u64::from(height).pow(2) <= side_limit;
        let fits_rate = settings
            .peak_bitrate()
            .is_none_or(|bitrate| bitrate <= limits.bitrate * 1_250);
        if frame_size <= limits.frame_size
            && per_second <= limits.macroblocks_per_second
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
    use crate::video_colour::VideoColour;

    fn settings(width: u32, height: u32, fps: u32, bits_per_second: u64) -> EncodeSettings {
        EncodeSettings {
            width,
            height,
            frame_rate: FrameRate {
                numerator: fps,
                denominator: 1,
            },
            keyframe_interval: 48,
            rate_control: RateControl::ConstantBitrate { bits_per_second },
            colour: VideoColour::BT709,
            quality_level: 0,
        }
    }

    #[test]
    fn levels_follow_table_a1() {
        // 1080p30 at 8 Mbit/s: 8160 macroblocks per frame, level 4.0.
        assert_eq!(level_idc(&settings(1920, 1080, 30, 8_000_000)), Some(40));
        // 1080p60: 489 600 macroblocks per second, level 4.2.
        assert_eq!(level_idc(&settings(1920, 1080, 60, 8_000_000)), Some(42));
        // 30 Mbit/s needs 4.1's bitrate (50 000 * 1.25 kbit/s).
        assert_eq!(level_idc(&settings(1920, 1080, 30, 30_000_000)), Some(41));
        // 720p30: 3600 macroblocks, level 3.1.
        assert_eq!(level_idc(&settings(1280, 720, 30, 3_000_000)), Some(31));
        // 4K30: 32 400 macroblocks, level 5.1.
        assert_eq!(level_idc(&settings(3840, 2160, 30, 20_000_000)), Some(51));
        // 8K does not fit at all.
        assert_eq!(level_idc(&settings(7680, 4320, 30, 20_000_000)), None);
    }
}
