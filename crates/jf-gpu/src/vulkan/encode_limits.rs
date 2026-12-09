//! `EncodeLimits`: what the driver allows for one encode profile.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::decode_limits;
use crate::vulkan::gpu_image;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

pub(crate) struct EncodeLimits {
    pub(crate) capabilities: vk::VideoCapabilitiesKHR,
    pub(crate) encode: vk::VideoEncodeCapabilitiesKHR,
    pub(crate) h264: vk::VideoEncodeH264CapabilitiesKHR,
}

impl EncodeLimits {
    /// The capabilities for `profile`, if NV12 serves as its source and
    /// DPB format.
    pub(crate) fn query(
        device: &VideoDevice,
        profile: &VideoProfile<vk::VideoEncodeH264ProfileInfoKHR>,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::KhrVideoQueueExtensionInstanceCommands;

        let mut h264 = vk::VideoEncodeH264CapabilitiesKHR::default();
        let mut encode = vk::VideoEncodeCapabilitiesKHR::default();
        let mut capabilities = vk::VideoCapabilitiesKHR::builder()
            .push_next(&mut h264)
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
        .map_err(|code| GpuError::NotSupported(format!("H.264 encode ({code})")))?;
        let mut capabilities = *capabilities;
        capabilities.next = std::ptr::null_mut();
        encode.next = std::ptr::null_mut();
        h264.next = std::ptr::null_mut();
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
            h264,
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
