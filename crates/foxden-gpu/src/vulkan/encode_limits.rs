//! `EncodeLimits`: what the driver allows for one encode profile.

use std::ops::RangeInclusive;

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::decode_limits;
use crate::vulkan::gpu_image;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// A codec's encode capability structure.
pub(crate) trait CodecCapabilities:
    vk::ExtendsVideoCapabilitiesKHR + vk::Cast<Target = Self> + Default
{
    /// The codec, for errors.
    const NAME: &'static str;

    /// Unlinks the structure from the chain it was queried in.
    fn clear_next(&mut self);

    /// The quantisers the device takes.
    fn quantisers(&self) -> RangeInclusive<i32>;

    /// How many references a P picture may use.
    fn p_picture_references(&self) -> u32;

    /// Whether rate control needs the frames left in the GOP with every
    /// picture.
    fn requires_gop_remaining_frames(&self) -> bool;
}

impl CodecCapabilities for vk::VideoEncodeH264CapabilitiesKHR {
    const NAME: &'static str = "H.264";

    fn clear_next(&mut self) {
        self.next = std::ptr::null_mut();
    }

    fn quantisers(&self) -> RangeInclusive<i32> {
        self.min_qp..=self.max_qp
    }

    fn p_picture_references(&self) -> u32 {
        self.max_p_picture_l0_reference_count
    }

    fn requires_gop_remaining_frames(&self) -> bool {
        self.requires_gop_remaining_frames == vk::TRUE
    }
}

impl CodecCapabilities for vk::VideoEncodeH265CapabilitiesKHR {
    const NAME: &'static str = "HEVC";

    fn clear_next(&mut self) {
        self.next = std::ptr::null_mut();
    }

    fn quantisers(&self) -> RangeInclusive<i32> {
        self.min_qp..=self.max_qp
    }

    fn p_picture_references(&self) -> u32 {
        self.max_p_picture_l0_reference_count
    }

    fn requires_gop_remaining_frames(&self) -> bool {
        self.requires_gop_remaining_frames == vk::TRUE
    }
}

/// AV1 `base_q_idx` steps per quantiser step: our quantisers follow
/// H.264's 0-51 scale, AV1's indexes run 0-255.
pub(crate) const AV1_Q_INDEX_PER_QP: u32 = 5;

impl CodecCapabilities for vk::VideoEncodeAV1CapabilitiesKHR {
    const NAME: &'static str = "AV1";

    fn clear_next(&mut self) {
        self.next = std::ptr::null_mut();
    }

    /// The device's q index range on the 0-51 scale, from 1: q index 0
    /// is lossless, which our frame headers do not code.
    fn quantisers(&self) -> RangeInclusive<i32> {
        let to_qp = |index: u32| i32::try_from(index).unwrap_or(i32::MAX);
        to_qp(self.min_q_index.div_ceil(AV1_Q_INDEX_PER_QP).max(1))
            ..=to_qp(self.max_q_index / AV1_Q_INDEX_PER_QP)
    }

    fn p_picture_references(&self) -> u32 {
        self.max_single_reference_count
    }

    fn requires_gop_remaining_frames(&self) -> bool {
        self.requires_gop_remaining_frames == vk::TRUE
    }
}

/// The capabilities of one encode profile: Vulkan's, the encode
/// operation's and the codec's (`C`).
pub(crate) struct EncodeLimits<C> {
    pub(crate) capabilities: vk::VideoCapabilitiesKHR,
    pub(crate) encode: vk::VideoEncodeCapabilitiesKHR,
    pub(crate) codec: C,
}

impl<C: CodecCapabilities> EncodeLimits<C> {
    /// The capabilities for `profile`, if NV12 serves as its source and
    /// DPB format.
    pub(crate) fn query<P>(
        device: &VideoDevice,
        profile: &VideoProfile<P>,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::KhrVideoQueueExtensionInstanceCommands;

        let mut codec = C::default();
        let mut encode = vk::VideoEncodeCapabilitiesKHR::default();
        let mut capabilities = vk::VideoCapabilitiesKHR::builder()
            .push_next(&mut codec)
            .push_next(&mut encode);
        // SAFETY: the profile chain and the answer chain live for the call.
        unsafe {
            device
                .instance()
                .get_physical_device_video_capabilities_khr(
                    device.physical(),
                    profile.profile(),
                    &mut capabilities,
                )
        }
        .map_err(|code| GpuError::NotSupported(format!("{} encode ({code})", C::NAME)))?;
        let mut capabilities = *capabilities;
        capabilities.next = std::ptr::null_mut();
        encode.next = std::ptr::null_mut();
        codec.clear_next();
        // Sources are also libplacebo's targets, rendered through plane
        // views: they need a mutable format.
        let plane_views =
            vk::ImageCreateFlags::MUTABLE_FORMAT | vk::ImageCreateFlags::EXTENDED_USAGE;
        for (usage, flags) in [
            (vk::ImageUsageFlags::VIDEO_ENCODE_SRC_KHR, plane_views),
            (
                vk::ImageUsageFlags::VIDEO_ENCODE_DPB_KHR,
                vk::ImageCreateFlags::empty(),
            ),
        ] {
            let info = vk::PhysicalDeviceVideoFormatInfoKHR {
                next: (&raw const *profile.list()).cast(),
                image_usage: usage,
                ..Default::default()
            };
            let formats = decode_limits::video_formats(device, &info)?;
            if !formats.iter().any(|format| {
                format.format == gpu_image::NV12 && format.image_create_flags.contains(flags)
            }) {
                return Err(GpuError::NotSupported(format!(
                    "NV12 images for {usage:?} with {flags:?}"
                )));
            }
        }
        Ok(Self {
            capabilities,
            encode,
            codec,
        })
    }

    /// Fails unless `extent` lies within the profile's coded sizes.
    pub(crate) fn check_extent(&self, extent: vk::Extent2D) -> Result<(), GpuError> {
        let (min, max) = (
            self.capabilities.min_coded_extent,
            self.capabilities.max_coded_extent,
        );
        if extent.width < min.width
            || extent.height < min.height
            || extent.width > max.width
            || extent.height > max.height
        {
            return Err(GpuError::NotSupported(format!(
                "a coded size of {}x{} (the device encodes {}x{} to {}x{})",
                extent.width, extent.height, min.width, min.height, max.width, max.height
            )));
        }
        Ok(())
    }
}
