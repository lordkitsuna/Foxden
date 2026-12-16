//! `VideoProfile`: the video profile chain of one session, boxed because
//! its structures point at each other.

use vulkanalia::vk;
use vulkanalia::vk::video;

use crate::vulkan::picture_format::PictureFormat;

/// `VkVideoProfileInfoKHR` → a codec profile structure `C`, and a
/// one-entry `VkVideoProfileListInfoKHR` for images and buffers.
pub(crate) struct VideoProfile<C> {
    chain: Box<Chain<C>>,
}

struct Chain<C> {
    codec: C,
    profile: vk::VideoProfileInfoKHR,
    list: vk::VideoProfileListInfoKHR,
}

impl VideoProfile<vk::VideoDecodeH264ProfileInfoKHR> {
    /// H.264 decode, progressive 8-bit 4:2:0, for `profile_idc`.
    pub(crate) fn h264_decode(profile_idc: video::StdVideoH264ProfileIdc) -> Self {
        let codec = vk::VideoDecodeH264ProfileInfoKHR {
            std_profile_idc: profile_idc,
            picture_layout: vk::VideoDecodeH264PictureLayoutFlagsKHR::PROGRESSIVE,
            ..Default::default()
        };
        Self::new(
            codec,
            vk::VideoCodecOperationFlagsKHR::DECODE_H264,
            PictureFormat::Nv12,
        )
    }
}

impl VideoProfile<vk::VideoDecodeH265ProfileInfoKHR> {
    /// HEVC decode, 4:2:0 in `format`, for `profile_idc`.
    pub(crate) fn h265_decode(
        profile_idc: video::StdVideoH265ProfileIdc,
        format: PictureFormat,
    ) -> Self {
        let codec = vk::VideoDecodeH265ProfileInfoKHR {
            std_profile_idc: profile_idc,
            ..Default::default()
        };
        Self::new(codec, vk::VideoCodecOperationFlagsKHR::DECODE_H265, format)
    }
}

impl VideoProfile<vk::VideoDecodeAV1ProfileInfoKHR> {
    /// AV1 Main decode, 4:2:0 in `format`, without film grain (the
    /// reconstructed frames; ADR 0052).
    pub(crate) fn av1_decode(format: PictureFormat) -> Self {
        let codec = vk::VideoDecodeAV1ProfileInfoKHR {
            std_profile: video::STD_VIDEO_AV1_PROFILE_MAIN,
            film_grain_support: vk::FALSE,
            ..Default::default()
        };
        Self::new(codec, vk::VideoCodecOperationFlagsKHR::DECODE_AV1, format)
    }
}

impl VideoProfile<vk::VideoDecodeVP9ProfileInfoKHR> {
    /// VP9 decode, 4:2:0 in `format`: profile 0 for 8 bits, 2 for 10.
    pub(crate) fn vp9_decode(format: PictureFormat) -> Self {
        let std_profile = match format {
            PictureFormat::Nv12 => video::STD_VIDEO_VP9_PROFILE_0,
            PictureFormat::P010 => video::STD_VIDEO_VP9_PROFILE_2,
        };
        let codec = vk::VideoDecodeVP9ProfileInfoKHR {
            std_profile,
            ..Default::default()
        };
        Self::new(codec, vk::VideoCodecOperationFlagsKHR::DECODE_VP9, format)
    }
}

impl VideoProfile<vk::VideoEncodeH264ProfileInfoKHR> {
    /// H.264 encode, 8-bit 4:2:0, for `profile_idc`.
    pub(crate) fn h264_encode(profile_idc: video::StdVideoH264ProfileIdc) -> Self {
        let codec = vk::VideoEncodeH264ProfileInfoKHR {
            std_profile_idc: profile_idc,
            ..Default::default()
        };
        Self::new(
            codec,
            vk::VideoCodecOperationFlagsKHR::ENCODE_H264,
            PictureFormat::Nv12,
        )
    }
}

impl VideoProfile<vk::VideoEncodeH265ProfileInfoKHR> {
    /// HEVC Main encode, 8-bit 4:2:0.
    pub(crate) fn h265_encode() -> Self {
        let codec = vk::VideoEncodeH265ProfileInfoKHR {
            std_profile_idc: video::STD_VIDEO_H265_PROFILE_IDC_MAIN,
            ..Default::default()
        };
        Self::new(
            codec,
            vk::VideoCodecOperationFlagsKHR::ENCODE_H265,
            PictureFormat::Nv12,
        )
    }
}

impl VideoProfile<vk::VideoEncodeAV1ProfileInfoKHR> {
    /// AV1 Main encode, 8-bit 4:2:0.
    pub(crate) fn av1_encode() -> Self {
        let codec = vk::VideoEncodeAV1ProfileInfoKHR {
            std_profile: video::STD_VIDEO_AV1_PROFILE_MAIN,
            ..Default::default()
        };
        Self::new(
            codec,
            vk::VideoCodecOperationFlagsKHR::ENCODE_AV1,
            PictureFormat::Nv12,
        )
    }
}

impl<C> VideoProfile<C> {
    fn new(codec: C, operation: vk::VideoCodecOperationFlagsKHR, format: PictureFormat) -> Self {
        let mut chain = Box::new(Chain {
            codec,
            profile: vk::VideoProfileInfoKHR {
                video_codec_operation: operation,
                chroma_subsampling: vk::VideoChromaSubsamplingFlagsKHR::_420,
                luma_bit_depth: format.component_depth(),
                chroma_bit_depth: format.component_depth(),
                ..Default::default()
            },
            list: vk::VideoProfileListInfoKHR {
                profile_count: 1,
                ..Default::default()
            },
        });
        // The box does not move its contents, so these stay valid.
        chain.profile.next = (&raw const chain.codec).cast();
        chain.list.profiles = &raw const chain.profile;
        Self { chain }
    }

    pub(crate) fn profile(&self) -> &vk::VideoProfileInfoKHR {
        &self.chain.profile
    }

    pub(crate) fn list(&self) -> &vk::VideoProfileListInfoKHR {
        &self.chain.list
    }
}
