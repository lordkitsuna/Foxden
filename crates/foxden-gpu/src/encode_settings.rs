//! `EncodeSettings`: what a video encode (H.264, HEVC) produces.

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

/// The stream an `H264Encoder` (High profile) or `HevcEncoder` (Main)
/// writes: progressive, keyframes and P pictures with one reference (no
/// B pictures, so output order is decode order).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncodeSettings {
    /// The picture size in luma samples (even); the coded size is rounded
    /// up to whole macroblocks (or coding blocks) and cropped in the SPS.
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
    /// The driver's encode quality level: 0 (its default) up to one
    /// below the encoder's `quality_levels()`; what a level changes is
    /// the driver's choice.
    pub quality_level: u32,
}

/// The longest keyframe interval taken (picture order counts stay far
/// inside their range).
pub const MAX_KEYFRAME_INTERVAL: u32 = 1 << 16;

impl Default for EncodeSettings {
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
            quality_level: 0,
        }
    }
}

impl EncodeSettings {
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
    #[cfg(feature = "vulkan")]
    pub(crate) fn peak_bitrate(&self) -> Option<u64> {
        match self.rate_control {
            RateControl::ConstantBitrate { bits_per_second } => Some(bits_per_second),
            RateControl::VariableBitrate {
                max_bits_per_second,
                ..
            } => Some(max_bits_per_second),
            RateControl::ConstantQuantiser { .. } => None,
        }
    }
}
