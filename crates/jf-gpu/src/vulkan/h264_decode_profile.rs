//! `H264DecodeProfile`: the video profile chain for one H.264 decode
//! session, boxed because its structures point at each other.

use vulkanalia::vk;
use vulkanalia::vk::video;

/// `VkVideoProfileInfoKHR` → `VkVideoDecodeH264ProfileInfoKHR`, and a
/// one-entry `VkVideoProfileListInfoKHR` for images and buffers.
pub(crate) struct H264DecodeProfile {
    chain: Box<Chain>,
}

struct Chain {
    codec: vk::VideoDecodeH264ProfileInfoKHR,
    profile: vk::VideoProfileInfoKHR,
    list: vk::VideoProfileListInfoKHR,
}

impl H264DecodeProfile {
    /// The progressive 8-bit 4:2:0 profile for `profile_idc`.
    pub(crate) fn new(profile_idc: video::StdVideoH264ProfileIdc) -> Self {
        let mut chain = Box::new(Chain {
            codec: vk::VideoDecodeH264ProfileInfoKHR {
                std_profile_idc: profile_idc,
                picture_layout: vk::VideoDecodeH264PictureLayoutFlagsKHR::PROGRESSIVE,
                ..Default::default()
            },
            profile: vk::VideoProfileInfoKHR {
                video_codec_operation: vk::VideoCodecOperationFlagsKHR::DECODE_H264,
                chroma_subsampling: vk::VideoChromaSubsamplingFlagsKHR::_420,
                luma_bit_depth: vk::VideoComponentBitDepthFlagsKHR::_8,
                chroma_bit_depth: vk::VideoComponentBitDepthFlagsKHR::_8,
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
