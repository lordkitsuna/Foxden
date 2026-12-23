//! `VideoDevice`: a logical device with the video decode queue (and the
//! encode queue, when there is one) of the chosen GPU, and a general
//! queue (graphics, compute, transfer) for everything else.

use parking_lot::Mutex;
use parking_lot::MutexGuard;
use vulkanalia::Device;
use vulkanalia::Instance;
use vulkanalia::vk;

use crate::codec_profile::CodecDirection;
use crate::codec_profile::CodecProfile;
use crate::codec_profile::VideoCodec;
use crate::gpu_capabilities::GpuCapabilities;
use crate::gpu_error::GpuError;
use crate::vulkan::capability_query;
use crate::vulkan::device_choice::DeviceChoice;
use crate::vulkan::driver_quirks;
use crate::vulkan::driver_switches;
use crate::vulkan::vulkan_instance::VulkanInstance;

/// The device extensions the pipeline enables when the device has them
/// (the names it has are copied into `VideoDevice::extensions`, which the
/// create info borrows).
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
/// decode family, one in its encode family (when it has one) and one in
/// a general family.
pub struct VideoDevice {
    device: Device,
    capabilities: GpuCapabilities,
    driver_id: vk::DriverId,
    physical: vk::PhysicalDevice,
    memory: vk::PhysicalDeviceMemoryProperties,
    decode_queue: Queue,
    general_queue: Queue,
    encode_queue: Option<Queue>,
    /// The device extensions enabled (libplacebo is told about them).
    extensions: Vec<vk::ExtensionName>,
    /// Held while submitting to any queue or waiting for the device to
    /// be idle (Vulkan wants both externally synchronised); libplacebo
    /// takes it through its queue callbacks.
    queue_lock: Mutex<()>,
    /// Dropped after `device` (fields drop after `Drop::drop`).
    instance: VulkanInstance,
}

impl VideoDevice {
    /// Opens the GPU `probe` would describe.
    ///
    /// # Errors
    /// As `probe`, or the device cannot be created.
    pub fn open() -> Result<Self, GpuError> {
        let instance = VulkanInstance::new()?;
        let choice = DeviceChoice::choose(instance.instance())?;
        use vulkanalia::vk::DeviceV1_0;
        use vulkanalia::vk::InstanceV1_0;

        let capabilities = capabilities(&instance, &choice)?;
        let mut extensions = Vec::new();
        for extension in &WANTED_EXTENSIONS {
            if choice.extensions.contains(&extension.name) {
                extensions.push(extension.name);
            }
        }
        let device = create_device(&instance, &choice, &extensions)?;
        // SAFETY: `choice.physical` belongs to the instance.
        let memory = unsafe {
            instance
                .instance()
                .get_physical_device_memory_properties(choice.physical)
        };
        // SAFETY: the device was made with one queue in each family.
        let (decode, general, encode) = unsafe {
            (
                device.get_device_queue(choice.decode_family, 0),
                device.get_device_queue(choice.general_family, 0),
                choice.encode_family.map(|family| Queue {
                    family,
                    handle: device.get_device_queue(family, 0),
                }),
            )
        };
        Ok(Self {
            device,
            capabilities,
            driver_id: choice.driver_id,
            physical: choice.physical,
            memory,
            decode_queue: Queue {
                family: choice.decode_family,
                handle: decode,
            },
            general_queue: Queue {
                family: choice.general_family,
                handle: general,
            },
            encode_queue: encode,
            extensions,
            queue_lock: Mutex::new(()),
            instance,
        })
    }

    /// Which driver runs the device.
    pub(crate) fn driver_id(&self) -> vk::DriverId {
        self.driver_id
    }

    pub(crate) fn device(&self) -> &Device {
        &self.device
    }

    pub(crate) fn instance(&self) -> &Instance {
        self.instance.instance()
    }

    pub(crate) fn physical(&self) -> vk::PhysicalDevice {
        self.physical
    }

    /// Holds every queue of the device for a submit or an idle wait.
    pub(crate) fn lock_queues(&self) -> MutexGuard<'_, ()> {
        self.queue_lock.lock()
    }

    /// Waits until the device has nothing queued (holding the queues).
    pub(crate) fn wait_idle(&self) -> Result<(), GpuError> {
        use vulkanalia::vk::DeviceV1_0;

        let _queues = self.lock_queues();
        // SAFETY: the queue lock is held, so no queue is in use.
        unsafe { self.device.device_wait_idle() }
            .map_err(|code| GpuError::vulkan("vkDeviceWaitIdle", code))
    }

    /// The lock itself, for libplacebo's callbacks.
    pub(crate) fn queue_lock(&self) -> &Mutex<()> {
        &self.queue_lock
    }

    pub(crate) fn extensions(&self) -> &[vk::ExtensionName] {
        &self.extensions
    }

    pub(crate) fn encode_queue(&self) -> Option<Queue> {
        self.encode_queue
    }

    pub(crate) fn decode_queue(&self) -> Queue {
        self.decode_queue
    }

    pub(crate) fn general_queue(&self) -> Queue {
        self.general_queue
    }

    /// A memory type allowed by `allowed` with all of `required`, one
    /// with `preferred` as well when there is one (drivers list slower
    /// types first: NVIDIA's first type is system memory).
    pub(crate) fn memory_type_preferring(
        &self,
        allowed: u32,
        required: vk::MemoryPropertyFlags,
        preferred: vk::MemoryPropertyFlags,
    ) -> Option<u32> {
        self.memory_type(allowed, required | preferred)
            .or_else(|| self.memory_type(allowed, required))
    }

    /// A memory type allowed by `allowed` (a `memory_type_bits` mask)
    /// with all of `wanted`.
    pub(crate) fn memory_type(&self, allowed: u32, wanted: vk::MemoryPropertyFlags) -> Option<u32> {
        let count = usize::try_from(self.memory.memory_type_count).unwrap_or(0);
        let types = &self.memory.memory_types[..count];
        for (index, memory_type) in types.iter().enumerate() {
            let index = u32::try_from(index).expect("at most 32 memory types");
            if allowed & (1 << index) != 0 && memory_type.property_flags.contains(wanted) {
                return Some(index);
            }
        }
        None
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

/// A queue and the family it belongs to.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Queue {
    pub(crate) family: u32,
    pub(crate) handle: vk::Queue,
}

fn capabilities(
    instance: &VulkanInstance,
    choice: &DeviceChoice,
) -> Result<GpuCapabilities, GpuError> {
    let mut codecs = Vec::new();
    // VP9 decode and AV1 encode need their device features as well.
    let features = video_features(instance, choice);
    for direction in [CodecDirection::Decode, CodecDirection::Encode] {
        for profile in CodecProfile::ALL {
            if !features.allow(direction, profile.codec()) {
                continue;
            }
            let offered = capability_query::operation(direction, profile.codec())
                .is_some_and(|operation| choice.operations.contains(operation));
            if !offered {
                continue;
            }
            if driver_quirks::fault(choice.driver_id, direction, profile).is_some() {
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
        hidden_encoding: choice
            .encode_family
            .is_none()
            .then(|| driver_switches::hidden_encoding(choice.driver_id))
            .flatten(),
        codecs,
    })
}

/// The video features some codecs need besides their extensions.
#[derive(Debug, Clone, Copy)]
struct VideoFeatures {
    /// `videoDecodeVP9`.
    vp9_decode: bool,
    /// `videoEncodeAV1`.
    av1_encode: bool,
}

impl VideoFeatures {
    /// Whether `codec` in `direction` has the feature it needs.
    fn allow(self, direction: CodecDirection, codec: VideoCodec) -> bool {
        match (direction, codec) {
            (CodecDirection::Decode, VideoCodec::Vp9) => self.vp9_decode,
            (CodecDirection::Encode, VideoCodec::Av1) => self.av1_encode,
            _ => true,
        }
    }
}

/// The video features the device offers; a feature of an extension the
/// device lacks is not asked for (its structure may not be chained).
fn video_features(instance: &VulkanInstance, choice: &DeviceChoice) -> VideoFeatures {
    use vulkanalia::vk::HasBuilder;
    use vulkanalia::vk::InstanceV1_1;

    let offers = |extension: vk::Extension| choice.extensions.contains(&extension.name);
    let vp9_extension = offers(vk::KHR_VIDEO_DECODE_VP9_EXTENSION);
    let av1_extension = offers(vk::KHR_VIDEO_ENCODE_AV1_EXTENSION);
    let mut vp9 = vk::PhysicalDeviceVideoDecodeVP9FeaturesKHR::default();
    let mut av1 = vk::PhysicalDeviceVideoEncodeAV1FeaturesKHR::default();
    let mut features = vk::PhysicalDeviceFeatures2::builder();
    if vp9_extension {
        features = features.push_next(&mut vp9);
    }
    if av1_extension {
        features = features.push_next(&mut av1);
    }
    // SAFETY: `choice.physical` belongs to the instance; the chain holds
    // only structures of extensions the device offers and lives for the
    // call.
    unsafe {
        instance
            .instance()
            .get_physical_device_features2(choice.physical, &mut features);
    }
    VideoFeatures {
        vp9_decode: vp9_extension && vp9.video_decode_vp9 == vk::TRUE,
        av1_encode: av1_extension && av1.video_encode_av1 == vk::TRUE,
    }
}

/// The device, with libplacebo's required features (timeline semaphores,
/// host query reset) besides synchronization2.
fn create_device(
    instance: &VulkanInstance,
    choice: &DeviceChoice,
    extensions: &[vk::ExtensionName],
) -> Result<Device, GpuError> {
    use vulkanalia::vk::HasBuilder;

    let priorities = [1.0_f32];
    let mut queues = vec![
        vk::DeviceQueueCreateInfo::builder()
            .queue_family_index(choice.decode_family)
            .queue_priorities(&priorities),
    ];
    // One queue per family: decode first, then general and encode unless
    // they share a family.
    let mut families = vec![choice.decode_family];
    for family in [Some(choice.general_family), choice.encode_family] {
        let Some(family) = family else {
            continue;
        };
        if !families.contains(&family) {
            families.push(family);
            queues.push(
                vk::DeviceQueueCreateInfo::builder()
                    .queue_family_index(family)
                    .queue_priorities(&priorities),
            );
        }
    }
    let mut names = Vec::with_capacity(extensions.len());
    for extension in extensions {
        names.push(extension.as_ptr());
    }
    let mut vulkan12 = vk::PhysicalDeviceVulkan12Features::builder()
        .timeline_semaphore(true)
        .host_query_reset(true);
    let mut vulkan13 = vk::PhysicalDeviceVulkan13Features::builder().synchronization2(true);
    // VP9 decode and AV1 encode need their features as well as their
    // extensions.
    let mut vp9 = vk::PhysicalDeviceVideoDecodeVP9FeaturesKHR::builder().video_decode_vp9(true);
    let mut av1 = vk::PhysicalDeviceVideoEncodeAV1FeaturesKHR::builder().video_encode_av1(true);
    let mut info = vk::DeviceCreateInfo::builder()
        .queue_create_infos(&queues)
        .enabled_extension_names(&names)
        .push_next(&mut vulkan12)
        .push_next(&mut vulkan13);
    let features = video_features(instance, choice);
    if extensions.contains(&vk::KHR_VIDEO_DECODE_VP9_EXTENSION.name) && features.vp9_decode {
        info = info.push_next(&mut vp9);
    }
    if extensions.contains(&vk::KHR_VIDEO_ENCODE_AV1_EXTENSION.name) && features.av1_encode {
        info = info.push_next(&mut av1);
    }
    // SAFETY: `choice.physical` belongs to the instance; the families
    // exist with at least one queue; every named extension is offered by
    // the device; the features are core in Vulkan 1.2 (required of a 1.3
    // device); `info` and everything it points to lives for the call.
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
