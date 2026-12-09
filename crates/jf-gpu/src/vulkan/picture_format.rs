//! `PictureFormat`: the 4:2:0 formats decoded pictures are kept in.

use vulkanalia::vk;

/// Two planes, luma and interleaved chroma (Cb, Cr), of 8-bit samples
/// (NV12) or of 10-bit samples in the high bits of 16 (P010).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PictureFormat {
    Nv12,
    P010,
}

impl PictureFormat {
    /// The format for a bit depth Vulkan Video decodes (8 or 10).
    pub(crate) fn from_bit_depth(depth: u8) -> Option<Self> {
        match depth {
            8 => Some(Self::Nv12),
            10 => Some(Self::P010),
            _ => None,
        }
    }

    pub(crate) fn format(self) -> vk::Format {
        match self {
            Self::Nv12 => vk::Format::G8_B8R8_2PLANE_420_UNORM,
            Self::P010 => vk::Format::G10X6_B10X6R10X6_2PLANE_420_UNORM_3PACK16,
        }
    }

    /// The component depth of a video profile using it.
    pub(crate) fn component_depth(self) -> vk::VideoComponentBitDepthFlagsKHR {
        match self {
            Self::Nv12 => vk::VideoComponentBitDepthFlagsKHR::_8,
            Self::P010 => vk::VideoComponentBitDepthFlagsKHR::_10,
        }
    }

    /// Bytes a sample takes.
    pub(crate) fn sample_bytes(self) -> usize {
        match self {
            Self::Nv12 => 1,
            Self::P010 => 2,
        }
    }
}
