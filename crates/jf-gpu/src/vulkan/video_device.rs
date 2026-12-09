//! `VideoDevice`: a logical device with the video decode queue (and the
//! encode queue, when there is one) of the chosen GPU.

use vulkanalia::Device;
use vulkanalia::vk;

use crate::codec_profile::CodecDirection;
use crate::codec_profile::CodecProfile;
use crate::gpu_capabilities::GpuCapabilities;
use crate::gpu_error::GpuError;
use crate::vulkan::capability_query;
use crate::vulkan::device_choice::DeviceChoice;
use crate::vulkan::vulkan_instance::VulkanInstance;

/// The device extensions the pipeline enables when the device has them.
/// A `static`: the create info points into it, so its names must not be
/// copies that die with a loop iteration.
static WANTED_EXTENSIONS: [vk::Extension; 11] = [
    vk::KHR_VIDEO_QUEUE_EXTENSION,
    vk::KHR_VIDEO_DECODE_QUEUE_EXTENSION,
    vk::KHR_VIDEO_DECODE_H264_EXTENSION,
    vk::KHR_VIDEO_DECODE_H265_EXTENSION,
    vk::KHR_VIDEO_DECODE_AV1_EXTENSION,
    vk::KHR_VIDEO_DECODE_VP9_EXTENSION,
    vk::KHR_VIDEO_ENCODE_QUEUE_EXTENSION,
    vk::KHR_VIDEO_ENCODE_H264_EXTENSION,
    vk::KHR_VIDEO_ENCODE_H265_EXTENSION,
    vk::KHR_VIDEO_ENCODE_AV1_EXTENSION,
    vk::KHR_VIDEO_MAINTENANCE1_EXTENSION,
];

/// What the chosen GPU can decode and encode, without keeping a device.
///
/// # Errors
/// There is no Vulkan loader, no device with a video decode queue, or a
/// Vulkan call fails.
pub fn probe() -> Result<GpuCapabilities, GpuError> {
    let instance = VulkanInstance::new()?;
    let choice = DeviceChoice::choose(instance.instance())?;
    capabilities(&instance, &choice)
}

/// A logical device on the chosen GPU, made with one queue in its video
/// decode family and one in its encode family (when it has one).
pub struct VideoDevice {
    device: Device,
    capabilities: GpuCapabilities,
    /// Dropped after `device` (fields drop after `Drop::drop`).
    _instance: VulkanInstance,
}

impl VideoDevice {
    /// Opens the GPU `probe` would describe.
    ///
    /// # Errors
    /// As `probe`, or the device cannot be created.
    pub fn open() -> Result<Self, GpuError> {
        let instance = VulkanInstance::new()?;
        let choice = DeviceChoice::choose(instance.instance())?;
        let capabilities = capabilities(&instance, &choice)?;
        let device = create_device(&instance, &choice)?;
        Ok(Self {
            device,
            capabilities,
            _instance: instance,
        })
    }

    /// What the opened device decodes and encodes.
    #[must_use]
    pub fn capabilities(&self) -> &GpuCapabilities {
        &self.capabilities
    }

    /// Whether the device has a queue that encodes.
    #[must_use]
    pub fn can_encode(&self) -> bool {
        self.capabilities.encode_queue_family.is_some()
    }
}

impl Drop for VideoDevice {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;

        // SAFETY: nothing made from the device outlives `self`; waiting
        // for idle first lets queued work finish before destruction.
        unsafe {
            // A failed wait (a lost device) changes nothing about what
            // has to be destroyed.
            let _ = self.device.device_wait_idle();
            self.device.destroy_device(None);
        }
    }
}

fn capabilities(
    instance: &VulkanInstance,
    choice: &DeviceChoice,
) -> Result<GpuCapabilities, GpuError> {
    let mut codecs = Vec::new();
    for direction in [CodecDirection::Decode, CodecDirection::Encode] {
        for profile in CodecProfile::ALL {
            let offered = capability_query::operation(direction, profile.codec())
                .is_some_and(|operation| choice.operations.contains(operation));
            if !offered {
                continue;
            }
            if let Some(codec) = capability_query::capability(
                instance.instance(),
                choice.physical,
                direction,
                profile,
            )? {
                codecs.push(codec);
            }
        }
    }
    Ok(GpuCapabilities {
        device_name: choice.device_name.clone(),
        driver: choice.driver.clone(),
        decode_queue_family: Some(choice.decode_family),
        encode_queue_family: choice.encode_family,
        codecs,
    })
}

fn create_device(instance: &VulkanInstance, choice: &DeviceChoice) -> Result<Device, GpuError> {
    use vulkanalia::vk::HasBuilder;

    let priorities = [1.0_f32];
    let mut queues = vec![
        vk::DeviceQueueCreateInfo::builder()
            .queue_family_index(choice.decode_family)
            .queue_priorities(&priorities),
    ];
    if let Some(family) = choice.encode_family {
        queues.push(
            vk::DeviceQueueCreateInfo::builder()
                .queue_family_index(family)
                .queue_priorities(&priorities),
        );
    }
    let mut extensions = Vec::new();
    for extension in &WANTED_EXTENSIONS {
        if choice.extensions.contains(&extension.name) {
            extensions.push(extension.name.as_ptr());
        }
    }
    let mut vulkan13 = vk::PhysicalDeviceVulkan13Features::builder().synchronization2(true);
    let info = vk::DeviceCreateInfo::builder()
        .queue_create_infos(&queues)
        .enabled_extension_names(&extensions)
        .push_next(&mut vulkan13);
    // SAFETY: `choice.physical` belongs to the instance; the families
    // exist with at least one queue; every named extension is offered by
    // the device; `info` and everything it points to lives for the call.
    unsafe {
        instance
            .instance()
            .create_device(choice.physical, &info, None)
    }
    .map_err(|code| GpuError::Vulkan {
        call: "vkCreateDevice",
        code: code.to_string(),
    })
}
