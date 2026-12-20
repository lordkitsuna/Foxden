//! `vkGetPhysicalDeviceVideoCapabilitiesKHR` for one profile: the codec's
//! profile structure goes into the profile chain, its capability
//! structure into the answer's chain.

use vulkanalia::Instance;
use vulkanalia::vk;
use vulkanalia::vk::Cast;
use vulkanalia::vk::ExtendsVideoCapabilitiesKHR;
use vulkanalia::vk::ExtendsVideoProfileInfoKHR;
use vulkanalia::vk::video;

use crate::codec_capability::CodecCapability;
use crate::codec_capability::CodecLevel;
use crate::codec_capability::Extent;
use crate::codec_profile::CodecDirection;
use crate::codec_profile::CodecProfile;
use crate::codec_profile::VideoCodec;
use crate::gpu_error::GpuError;
use crate::vulkan::frame_alignment;
use crate::vulkan::std_level;

/// The codec operation flag Vulkan uses for `codec` in `direction`, if it
/// has one (VP9 is decode only).
pub(crate) fn operation(
    direction: CodecDirection,
    codec: VideoCodec,
) -> Option<vk::VideoCodecOperationFlagsKHR> {
    type Flags = vk::VideoCodecOperationFlagsKHR;
    Some(match (direction, codec) {
        (CodecDirection::Decode, VideoCodec::H264) => Flags::DECODE_H264,
        (CodecDirection::Decode, VideoCodec::Hevc) => Flags::DECODE_H265,
        (CodecDirection::Decode, VideoCodec::Av1) => Flags::DECODE_AV1,
        (CodecDirection::Decode, VideoCodec::Vp9) => Flags::DECODE_VP9,
        (CodecDirection::Encode, VideoCodec::H264) => Flags::ENCODE_H264,
        (CodecDirection::Encode, VideoCodec::Hevc) => Flags::ENCODE_H265,
        (CodecDirection::Encode, VideoCodec::Av1) => Flags::ENCODE_AV1,
        (CodecDirection::Encode, VideoCodec::Vp9) => return None,
    })
}

/// The rate control the GPU pipeline encodes with (foxden-media's
/// `gpu_encode_settings`).
const RATE_CONTROL: vk::VideoEncodeRateControlModeFlagsKHR =
    vk::VideoEncodeRateControlModeFlagsKHR::VBR;

/// Whether a profile answering `modes` is offered in `direction`: an
/// encode profile without `RATE_CONTROL` is not (Mesa 26.3's ANV encodes
/// AV1 only at a fixed quantiser), so its jobs go to ffmpeg rather than
/// failing when the encoder opens.
fn offered(direction: CodecDirection, modes: vk::VideoEncodeRateControlModeFlagsKHR) -> bool {
    direction == CodecDirection::Decode || modes.contains(RATE_CONTROL)
}

/// What `physical` can do with `profile` in `direction`; `None` when it
/// does not support it.
pub(crate) fn capability(
    instance: &Instance,
    physical: vk::PhysicalDevice,
    direction: CodecDirection,
    profile: CodecProfile,
) -> Result<Option<CodecCapability>, GpuError> {
    let query = CapabilityQuery {
        instance,
        physical,
        direction,
        profile,
    };
    match (direction, profile.codec()) {
        (CodecDirection::Decode, VideoCodec::H264) => query.h264_decode(),
        (CodecDirection::Decode, VideoCodec::Hevc) => query.hevc_decode(),
        (CodecDirection::Decode, VideoCodec::Av1) => query.av1_decode(),
        (CodecDirection::Decode, VideoCodec::Vp9) => query.vp9_decode(),
        (CodecDirection::Encode, VideoCodec::H264) => query.h264_encode(),
        (CodecDirection::Encode, VideoCodec::Hevc) => query.hevc_encode(),
        (CodecDirection::Encode, VideoCodec::Av1) => query.av1_encode(),
        (CodecDirection::Encode, VideoCodec::Vp9) => Ok(None),
    }
}

/// What the driver answered for one profile.
struct QueryLimits {
    video: vk::VideoCapabilitiesKHR,
    /// Defaults when decoding.
    encode: vk::VideoEncodeCapabilitiesKHR,
}

struct CapabilityQuery<'a> {
    instance: &'a Instance,
    physical: vk::PhysicalDevice,
    direction: CodecDirection,
    profile: CodecProfile,
}

impl CapabilityQuery<'_> {
    fn h264_decode(&self) -> Result<Option<CodecCapability>, GpuError> {
        let mut profile = vk::VideoDecodeH264ProfileInfoKHR {
            std_profile_idc: h264_profile(self.profile),
            picture_layout: vk::VideoDecodeH264PictureLayoutFlagsKHR::PROGRESSIVE,
            ..Default::default()
        };
        let mut codec = vk::VideoDecodeH264CapabilitiesKHR::default();
        let limits = self.run(&mut profile, &mut codec)?;
        Ok(limits.map(|limits| self.capability(&limits, std_level::h264(codec.max_level_idc))))
    }

    fn hevc_decode(&self) -> Result<Option<CodecCapability>, GpuError> {
        let mut profile = vk::VideoDecodeH265ProfileInfoKHR {
            std_profile_idc: hevc_profile(self.profile),
            ..Default::default()
        };
        let mut codec = vk::VideoDecodeH265CapabilitiesKHR::default();
        let limits = self.run(&mut profile, &mut codec)?;
        Ok(limits.map(|limits| self.capability(&limits, std_level::hevc(codec.max_level_idc))))
    }

    fn av1_decode(&self) -> Result<Option<CodecCapability>, GpuError> {
        let mut profile = vk::VideoDecodeAV1ProfileInfoKHR {
            std_profile: video::STD_VIDEO_AV1_PROFILE_MAIN,
            film_grain_support: vk::FALSE,
            ..Default::default()
        };
        let mut codec = vk::VideoDecodeAV1CapabilitiesKHR::default();
        let limits = self.run(&mut profile, &mut codec)?;
        Ok(limits.map(|limits| self.capability(&limits, std_level::av1(codec.max_level))))
    }

    fn vp9_decode(&self) -> Result<Option<CodecCapability>, GpuError> {
        let std_profile = if self.profile == CodecProfile::Vp9Profile2 {
            video::STD_VIDEO_VP9_PROFILE_2
        } else {
            video::STD_VIDEO_VP9_PROFILE_0
        };
        let mut profile = vk::VideoDecodeVP9ProfileInfoKHR {
            std_profile,
            ..Default::default()
        };
        let mut codec = vk::VideoDecodeVP9CapabilitiesKHR::default();
        let limits = self.run(&mut profile, &mut codec)?;
        Ok(limits.map(|limits| self.capability(&limits, std_level::vp9(codec.max_level))))
    }

    fn h264_encode(&self) -> Result<Option<CodecCapability>, GpuError> {
        let mut profile = vk::VideoEncodeH264ProfileInfoKHR {
            std_profile_idc: h264_profile(self.profile),
            ..Default::default()
        };
        let mut codec = vk::VideoEncodeH264CapabilitiesKHR::default();
        let limits = self.run(&mut profile, &mut codec)?;
        Ok(limits.map(|limits| self.capability(&limits, std_level::h264(codec.max_level_idc))))
    }

    fn hevc_encode(&self) -> Result<Option<CodecCapability>, GpuError> {
        let mut profile = vk::VideoEncodeH265ProfileInfoKHR {
            std_profile_idc: hevc_profile(self.profile),
            ..Default::default()
        };
        let mut codec = vk::VideoEncodeH265CapabilitiesKHR::default();
        let limits = self.run(&mut profile, &mut codec)?;
        Ok(limits.map(|limits| self.capability(&limits, std_level::hevc(codec.max_level_idc))))
    }

    fn av1_encode(&self) -> Result<Option<CodecCapability>, GpuError> {
        let mut profile = vk::VideoEncodeAV1ProfileInfoKHR {
            std_profile: video::STD_VIDEO_AV1_PROFILE_MAIN,
            ..Default::default()
        };
        let mut codec = vk::VideoEncodeAV1CapabilitiesKHR::default();
        let limits = self.run(&mut profile, &mut codec)?;
        Ok(limits.map(|limits| {
            // The steps `Av1Encoder` takes.
            let step = frame_alignment::av1(
                codec.coded_picture_alignment,
                limits.encode.encode_input_picture_granularity,
            );
            CodecCapability {
                frame_alignment: Some(extent(step)),
                ..self.capability(&limits, std_level::av1(codec.max_level))
            }
        }))
    }

    /// Asks the driver, with `codec_profile` in the profile chain and
    /// `codec_limits` (filled in) in the answer's chain.
    fn run<P, C>(
        &self,
        codec_profile: &mut P,
        codec_limits: &mut C,
    ) -> Result<Option<QueryLimits>, GpuError>
    where
        P: Cast<Target = P> + ExtendsVideoProfileInfoKHR,
        C: Cast<Target = C> + ExtendsVideoCapabilitiesKHR,
    {
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::KhrVideoQueueExtensionInstanceCommands;

        let Some(operation) = operation(self.direction, self.profile.codec()) else {
            return Ok(None);
        };
        let depth = if self.profile.bit_depth() == 10 {
            vk::VideoComponentBitDepthFlagsKHR::_10
        } else {
            vk::VideoComponentBitDepthFlagsKHR::_8
        };
        let profile_info = vk::VideoProfileInfoKHR::builder()
            .video_codec_operation(operation)
            .chroma_subsampling(vk::VideoChromaSubsamplingFlagsKHR::_420)
            .luma_bit_depth(depth)
            .chroma_bit_depth(depth)
            .push_next(codec_profile);
        let mut decode = vk::VideoDecodeCapabilitiesKHR::default();
        let mut encode = vk::VideoEncodeCapabilitiesKHR::default();
        let limits = vk::VideoCapabilitiesKHR::builder().push_next(codec_limits);
        let mut limits = match self.direction {
            CodecDirection::Decode => limits.push_next(&mut decode),
            CodecDirection::Encode => limits.push_next(&mut encode),
        };
        // SAFETY: `profile_info` and `limits` are well-formed chains whose
        // structures all live until the call returns, and `physical` came
        // from this instance.
        let result = unsafe {
            self.instance.get_physical_device_video_capabilities_khr(
                self.physical,
                &profile_info,
                &mut limits,
            )
        };
        match result {
            Ok(()) => {
                let video = *limits;
                Ok(offered(self.direction, encode.rate_control_modes)
                    .then_some(QueryLimits { video, encode }))
            }
            Err(code) if is_unsupported(code) => Ok(None),
            Err(code) => Err(GpuError::Vulkan {
                call: "vkGetPhysicalDeviceVideoCapabilitiesKHR",
                code: code.to_string(),
            }),
        }
    }

    fn capability(&self, limits: &QueryLimits, max_level: Option<CodecLevel>) -> CodecCapability {
        CodecCapability {
            direction: self.direction,
            profile: self.profile,
            min_extent: extent(limits.video.min_coded_extent),
            max_extent: extent(limits.video.max_coded_extent),
            max_reference_slots: limits.video.max_dpb_slots,
            max_active_references: limits.video.max_active_reference_pictures,
            max_level,
            frame_alignment: None,
        }
    }
}

fn extent(extent: vk::Extent2D) -> Extent {
    Extent::new(extent.width, extent.height)
}

fn h264_profile(profile: CodecProfile) -> video::StdVideoH264ProfileIdc {
    match profile {
        CodecProfile::H264Baseline => video::STD_VIDEO_H264_PROFILE_IDC_BASELINE,
        CodecProfile::H264Main => video::STD_VIDEO_H264_PROFILE_IDC_MAIN,
        _ => video::STD_VIDEO_H264_PROFILE_IDC_HIGH,
    }
}

fn hevc_profile(profile: CodecProfile) -> video::StdVideoH265ProfileIdc {
    if profile == CodecProfile::HevcMain10 {
        video::STD_VIDEO_H265_PROFILE_IDC_MAIN_10
    } else {
        video::STD_VIDEO_H265_PROFILE_IDC_MAIN
    }
}

/// The errors that mean "this profile is not supported" rather than a
/// failure.
fn is_unsupported(code: vk::ErrorCode) -> bool {
    [
        vk::ErrorCode::VIDEO_PROFILE_OPERATION_NOT_SUPPORTED_KHR,
        vk::ErrorCode::VIDEO_PROFILE_FORMAT_NOT_SUPPORTED_KHR,
        vk::ErrorCode::VIDEO_PROFILE_CODEC_NOT_SUPPORTED_KHR,
        vk::ErrorCode::VIDEO_PICTURE_LAYOUT_NOT_SUPPORTED_KHR,
        vk::ErrorCode::VIDEO_STD_VERSION_NOT_SUPPORTED_KHR,
        vk::ErrorCode::FORMAT_NOT_SUPPORTED,
    ]
    .contains(&code)
}

#[cfg(test)]
mod tests {
    use vulkanalia::vk;

    use super::offered;
    use crate::codec_profile::CodecDirection;

    #[test]
    fn encode_profiles_need_variable_bitrate() {
        type Modes = vk::VideoEncodeRateControlModeFlagsKHR;
        let fixed = Modes::DEFAULT | Modes::DISABLED;
        assert!(!offered(CodecDirection::Encode, fixed));
        assert!(offered(
            CodecDirection::Encode,
            fixed | Modes::CBR | Modes::VBR
        ));
        assert!(offered(CodecDirection::Decode, Modes::empty()));
    }
}
