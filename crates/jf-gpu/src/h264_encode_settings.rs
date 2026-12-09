//! `H264EncodeSettings`: what an H.264 encode produces.

use crate::video_colour::VideoColour;

/// Frames per second as a fraction (24000/1001 for 23.976).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRate {
    /// Frames per `denominator` seconds.
    pub numerator: u32,
    /// Seconds per `numerator` frames.
    pub denominator: u32,
}

/// A picture size in whole macroblocks (16x16 luma samples).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MacroblockSize {
    pub columns: u32,
    pub rows: u32,
}

/// How the encoder spends bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RateControl {
    /// A constant bitrate.
    ConstantBitrate { bits_per_second: u64 },
    /// An average bitrate with peaks up to a maximum.
    VariableBitrate {
        average_bits_per_second: u64,
        max_bits_per_second: u64,
    },
    /// Every picture at one quantiser (1-51), no rate control.
    ConstantQuantiser { qp: u8 },
}

/// The stream an `H264Encoder` writes: High profile, progressive, IDR and
/// P pictures with one reference (no B pictures, so output order is
/// decode order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct H264EncodeSettings {
    /// The picture size in luma samples (even); the coded size is rounded
    /// up to whole macroblocks and cropped in the SPS.
    pub width: u32,
    /// The picture height in luma samples (even).
    pub height: u32,
    /// Written to the VUI timing and given to rate control.
    pub frame_rate: FrameRate,
    /// Pictures from one IDR picture to the next (1: all intra; at most
    /// `MAX_KEYFRAME_INTERVAL`).
    pub keyframe_interval: u32,
    /// How bits are spent.
    pub rate_control: RateControl,
    /// Written to the VUI.
    pub colour: VideoColour,
}

/// The longest keyframe interval taken (picture order counts stay far
/// inside their range).
pub const MAX_KEYFRAME_INTERVAL: u32 = 1 << 16;

impl Default for H264EncodeSettings {
    /// 720p at 24 frames per second, 4 Mbit/s CBR, a keyframe every two
    /// seconds, BT.709.
    fn default() -> Self {
        Self {
            width: 1280,
            height: 720,
            frame_rate: FrameRate {
                numerator: 24,
                denominator: 1,
            },
            keyframe_interval: 48,
            rate_control: RateControl::ConstantBitrate {
                bits_per_second: 4_000_000,
            },
            colour: VideoColour::BT709,
        }
    }
}

/// One row of H.264 table A-1: `level_idc` and its limits (macroblocks
/// per second and per frame, the VCL bitrate in 1000 bit/s for the
/// Baseline, Main and Extended profiles).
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

impl H264EncodeSettings {
    /// The size in whole macroblocks.
    #[must_use]
    pub fn macroblocks(&self) -> MacroblockSize {
        MacroblockSize {
            columns: self.width.div_ceil(16),
            rows: self.height.div_ceil(16),
        }
    }

    /// The highest bitrate the stream may reach, in bit/s (`None`
    /// without rate control).
    fn peak_bitrate(&self) -> Option<u64> {
        match self.rate_control {
            RateControl::ConstantBitrate { bits_per_second } => Some(bits_per_second),
            RateControl::VariableBitrate {
                max_bits_per_second,
                ..
            } => Some(max_bits_per_second),
            RateControl::ConstantQuantiser { .. } => None,
        }
    }

    /// The lowest High profile `level_idc` whose limits hold the size,
    /// frame rate and bitrate (table A-1, High's bitrate factor 1.25), or
    /// `None` when even level 5.2 does not. The stream's level, for
    /// codec strings (`avc1.6400xx`).
    #[must_use]
    pub fn level_idc(&self) -> Option<u8> {
        let MacroblockSize {
            columns: width,
            rows: height,
        } = self.macroblocks();
        let frame_size = u64::from(width) * u64::from(height);
        let numerator = u64::from(self.frame_rate.numerator);
        let denominator = u64::from(self.frame_rate.denominator.max(1));
        let per_second = (frame_size * numerator).div_ceil(denominator);
        for limits in &LEVELS {
            // Each side at most sqrt(8 * MaxFS) macroblocks (A.3.1 f, g).
            let side_limit = 8 * limits.frame_size;
            let fits_sides =
                u64::from(width).pow(2) <= side_limit && u64::from(height).pow(2) <= side_limit;
            let fits_rate = self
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(width: u32, height: u32, fps: u32, bits_per_second: u64) -> H264EncodeSettings {
        H264EncodeSettings {
            width,
            height,
            frame_rate: FrameRate {
                numerator: fps,
                denominator: 1,
            },
            keyframe_interval: 48,
            rate_control: RateControl::ConstantBitrate { bits_per_second },
            colour: VideoColour::BT709,
        }
    }

    #[test]
    fn levels_follow_table_a1() {
        // 1080p30 at 8 Mbit/s: 8160 macroblocks per frame, level 4.0.
        assert_eq!(settings(1920, 1080, 30, 8_000_000).level_idc(), Some(40));
        // 1080p60: 489 600 macroblocks per second, level 4.2.
        assert_eq!(settings(1920, 1080, 60, 8_000_000).level_idc(), Some(42));
        // 30 Mbit/s needs 4.1's bitrate (50 000 * 1.25 kbit/s).
        assert_eq!(settings(1920, 1080, 30, 30_000_000).level_idc(), Some(41));
        // 720p30: 3600 macroblocks, level 3.1.
        assert_eq!(settings(1280, 720, 30, 3_000_000).level_idc(), Some(31));
        // 4K30: 32 400 macroblocks, level 5.1.
        assert_eq!(settings(3840, 2160, 30, 20_000_000).level_idc(), Some(51));
        // 8K does not fit at all.
        assert_eq!(settings(7680, 4320, 30, 20_000_000).level_idc(), None);
    }
}
