//! `VideoProfile`: the video profile chain of one session, boxed because
//! its structures point at each other.

use vulkanalia::vk;
use vulkanalia::vk::video;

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
        Self::new(codec, vk::VideoCodecOperationFlagsKHR::DECODE_H264)
    }
}

impl VideoProfile<vk::VideoEncodeH264ProfileInfoKHR> {
    /// H.264 encode, 8-bit 4:2:0, for `profile_idc`.
    pub(crate) fn h264_encode(profile_idc: video::StdVideoH264ProfileIdc) -> Self {
        let codec = vk::VideoEncodeH264ProfileInfoKHR {
            std_profile_idc: profile_idc,
            ..Default::default()
        };
        Self::new(codec, vk::VideoCodecOperationFlagsKHR::ENCODE_H264)
    }
}

impl<C> VideoProfile<C> {
    fn new(codec: C, operation: vk::VideoCodecOperationFlagsKHR) -> Self {
        let mut chain = Box::new(Chain {
            codec,
            profile: vk::VideoProfileInfoKHR {
                video_codec_operation: operation,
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
