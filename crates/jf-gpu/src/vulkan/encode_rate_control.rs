//! `EncodeRateControl`: the rate control state of an encode session as
//! one boxed chain (`VkVideoEncodeRateControlInfoKHR` → its H.264 or
//! HEVC part, and one layer), given at the reset and with every later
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
    layer: vk::VideoEncodeRateControlLayerInfoKHR,
}

impl EncodeRateControl {
    /// The rate control `settings` ask for, for a `codec` (H.264 or
    /// HEVC) session.
    pub(crate) fn new(settings: &EncodeSettings, codec: VideoCodec) -> Self {
        let (mode, average, maximum) = match settings.rate_control {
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
            VideoCodec::Av1 | VideoCodec::Vp9 => panic!("no {} encoder", codec.as_str()),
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
