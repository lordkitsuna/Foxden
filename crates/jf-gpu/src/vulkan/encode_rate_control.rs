//! `EncodeRateControl`: the rate control state of an encode session as
//! one boxed chain (`VkVideoEncodeRateControlInfoKHR` → its H.264, HEVC
//! or AV1 part, and one layer), given at the reset and with every later
//! `vkCmdBeginVideoCodingKHR`.

use vulkanalia::vk;

use crate::codec_profile::VideoCodec;
use crate::encode_settings::EncodeSettings;
use crate::encode_settings::RateControl;

pub(crate) struct EncodeRateControl {
    chain: Box<Chain>,
}

struct Chain {
    info: vk::VideoEncodeRateControlInfoKHR,
    h264: vk::VideoEncodeH264RateControlInfoKHR,
    h265: vk::VideoEncodeH265RateControlInfoKHR,
    av1: vk::VideoEncodeAV1RateControlInfoKHR,
    layer: vk::VideoEncodeRateControlLayerInfoKHR,
}

impl EncodeRateControl {
    /// The rate control `settings` ask for, for a `codec` (H.264, HEVC or
    /// AV1) session.
    pub(crate) fn new(settings: &EncodeSettings, codec: VideoCodec) -> Self {
        let Mode {
            mode,
            average,
            maximum,
        } = Mode::new(settings.rate_control);
        let layers = u32::from(mode != vk::VideoEncodeRateControlModeFlagsKHR::DISABLED);
        let mut chain = Box::new(Chain {
            info: vk::VideoEncodeRateControlInfoKHR {
                rate_control_mode: mode,
                layer_count: layers,
                // A one-second buffer, half full at the start.
                virtual_buffer_size_in_ms: if layers == 0 { 0 } else { 1000 },
                initial_virtual_buffer_size_in_ms: if layers == 0 { 0 } else { 500 },
                ..Default::default()
            },
            h264: vk::VideoEncodeH264RateControlInfoKHR {
                flags: vk::VideoEncodeH264RateControlFlagsKHR::REGULAR_GOP
                    | vk::VideoEncodeH264RateControlFlagsKHR::REFERENCE_PATTERN_FLAT,
                gop_frame_count: settings.keyframe_interval,
                idr_period: settings.keyframe_interval,
                temporal_layer_count: layers,
                ..Default::default()
            },
            h265: vk::VideoEncodeH265RateControlInfoKHR {
                flags: vk::VideoEncodeH265RateControlFlagsKHR::REGULAR_GOP
                    | vk::VideoEncodeH265RateControlFlagsKHR::REFERENCE_PATTERN_FLAT,
                gop_frame_count: settings.keyframe_interval,
                idr_period: settings.keyframe_interval,
                sub_layer_count: layers,
                ..Default::default()
            },
            av1: vk::VideoEncodeAV1RateControlInfoKHR {
                flags: vk::VideoEncodeAV1RateControlFlagsKHR::VIDEO_ENCODE_AV1_RATE_CONTROL_REGULAR_GOP
                    | vk::VideoEncodeAV1RateControlFlagsKHR::VIDEO_ENCODE_AV1_RATE_CONTROL_REFERENCE_PATTERN_FLAT,
                gop_frame_count: settings.keyframe_interval,
                key_frame_period: settings.keyframe_interval,
                temporal_layer_count: layers,
                ..Default::default()
            },
            layer: vk::VideoEncodeRateControlLayerInfoKHR {
                average_bitrate: average,
                max_bitrate: maximum,
                frame_rate_numerator: settings.frame_rate.numerator,
                frame_rate_denominator: settings.frame_rate.denominator,
                ..Default::default()
            },
        });
        // The box does not move its contents, so these stay valid.
        chain.info.next = match codec {
            VideoCodec::H264 => (&raw const chain.h264).cast(),
            VideoCodec::Hevc => (&raw const chain.h265).cast(),
            VideoCodec::Av1 => (&raw const chain.av1).cast(),
            VideoCodec::Vp9 => panic!("no VP9 encoder"),
        };
        if layers > 0 {
            chain.info.layers = &raw const chain.layer;
        }
        Self { chain }
    }

    /// The head of the chain, valid while `self` lives.
    pub(crate) fn info(&self) -> &vk::VideoEncodeRateControlInfoKHR {
        &self.chain.info
    }
}

/// The Vulkan rate control mode for a `RateControl`, and its average and
/// peak bitrates (0 without rate control).
struct Mode {
    mode: vk::VideoEncodeRateControlModeFlagsKHR,
    average: u64,
    maximum: u64,
}

impl Mode {
    fn new(rate_control: RateControl) -> Self {
        let (mode, average, maximum) = match rate_control {
            RateControl::ConstantBitrate { bits_per_second } => (
                vk::VideoEncodeRateControlModeFlagsKHR::CBR,
                bits_per_second,
                bits_per_second,
            ),
            RateControl::VariableBitrate {
                average_bits_per_second,
                max_bits_per_second,
            } => (
                vk::VideoEncodeRateControlModeFlagsKHR::VBR,
                average_bits_per_second,
                max_bits_per_second,
            ),
            RateControl::ConstantQuantiser { .. } => {
                (vk::VideoEncodeRateControlModeFlagsKHR::DISABLED, 0, 0)
            }
        };
        Self {
            mode,
            average,
            maximum,
        }
    }
}
