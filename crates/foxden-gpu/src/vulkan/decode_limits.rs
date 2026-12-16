//! `DecodeLimits`: what the driver allows for one decode profile.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::picture_format::PictureFormat;
use crate::vulkan::video_device::VideoDevice;
use crate::vulkan::video_profile::VideoProfile;

/// Where a driver writes decoded pictures for output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputMode {
    /// Into the picture's DPB slot; output pictures are read from there.
    InDpb,
    /// Into an output image of its own, besides the DPB slot.
    Distinct,
}

/// The capabilities of a profile, and where output pictures go.
pub(crate) struct DecodeLimits {
    pub(crate) capabilities: vk::VideoCapabilitiesKHR,
    pub(crate) output: OutputMode,
}

impl DecodeLimits {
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
                "a coded size of {}x{} (the device decodes {}x{} to {}x{})",
                extent.width, extent.height, min.width, min.height, max.width, max.height
            )));
        }
        Ok(())
    }

    /// The capabilities for `profile` (`codec` takes the codec's own
    /// answer), if `format` serves as its DPB and output format.
    pub(crate) fn query<P, C>(
        device: &VideoDevice,
        profile: &VideoProfile<P>,
        codec: &mut C,
        format: PictureFormat,
    ) -> Result<Self, GpuError>
    where
        C: vk::Cast<Target = C> + vk::ExtendsVideoCapabilitiesKHR,
    {
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::KhrVideoQueueExtensionInstanceCommands;

        let mut decode = vk::VideoDecodeCapabilitiesKHR::default();
        let mut capabilities = vk::VideoCapabilitiesKHR::builder()
            .push_next(codec)
            .push_next(&mut decode);
        let instance = device.instance();
        // SAFETY: the profile chain and the answer chain live for the call.
        unsafe {
            instance.get_physical_device_video_capabilities_khr(
                device.physical(),
                profile.profile(),
                &mut capabilities,
            )
        }
        .map_err(|code| GpuError::NotSupported(format!("this decode profile ({code})")))?;
        let mut capabilities = *capabilities;
        capabilities.next = std::ptr::null_mut();
        let flags = decode.flags;
        let output = if flags.contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_DISTINCT) {
            OutputMode::Distinct
        } else if flags.contains(vk::VideoDecodeCapabilityFlagsKHR::DPB_AND_OUTPUT_COINCIDE) {
            OutputMode::InDpb
        } else {
            return Err(GpuError::NotSupported(
                "a decoder without output mode".to_owned(),
            ));
        };
        let output_usage = match output {
            OutputMode::InDpb => vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR,
            OutputMode::Distinct => vk::ImageUsageFlags::VIDEO_DECODE_DST_KHR,
        };
        for usage in [vk::ImageUsageFlags::VIDEO_DECODE_DPB_KHR, output_usage] {
            let info = vk::PhysicalDeviceVideoFormatInfoKHR {
                next: (&raw const *profile.list()).cast(),
                image_usage: usage,
                ..Default::default()
            };
            let formats = video_formats(device, &info)?;
            if !formats
                .iter()
                .any(|offered| offered.format == format.format())
            {
                return Err(GpuError::NotSupported(format!(
                    "{format:?} images for {usage:?}"
                )));
            }
        }
        Ok(Self {
            capabilities,
            output,
        })
    }
}

/// The image formats the device offers for `info`. vulkanalia's wrapper
/// hands the driver uninitialised structures (no `sType`), so this calls
/// the command.
pub(crate) fn video_formats(
    device: &VideoDevice,
    info: &vk::PhysicalDeviceVideoFormatInfoKHR,
) -> Result<Vec<vk::VideoFormatPropertiesKHR>, GpuError> {
    use vulkanalia::vk::InstanceV1_0;

    let command = device
        .instance()
        .commands()
        .get_physical_device_video_format_properties_khr;
    let mut count = 0_u32;
    // SAFETY: `info` and its chain live for the call; a null array asks
    // for the count.
    let result = unsafe { command(device.physical(), info, &mut count, std::ptr::null_mut()) };
    if result != vk::Result::SUCCESS {
        return Err(GpuError::vulkan(
            "vkGetPhysicalDeviceVideoFormatPropertiesKHR",
            result.into(),
        ));
    }
    let mut formats = vec![vk::VideoFormatPropertiesKHR::default(); count as usize];
    // SAFETY: the array holds `count` initialised structures.
    let result = unsafe { command(device.physical(), info, &mut count, formats.as_mut_ptr()) };
    if result != vk::Result::SUCCESS {
        return Err(GpuError::vulkan(
            "vkGetPhysicalDeviceVideoFormatPropertiesKHR",
            result.into(),
        ));
    }
    formats.truncate(count as usize);
    Ok(formats)
}
