//! `DeviceChoice`: the physical device the pipeline uses, and its video
//! queue families.

use std::ffi::c_void;

use vulkanalia::Instance;
use vulkanalia::Version;
use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::driver_switches;
use crate::vulkan::vulkan_instance::NEEDED_VERSION;

/// A device with a video decode queue.
pub(crate) struct DeviceChoice {
    pub(crate) physical: vk::PhysicalDevice,
    pub(crate) device_name: String,
    pub(crate) driver: String,
    /// Which driver it is, for its known faults (`driver_quirks`).
    pub(crate) driver_id: vk::DriverId,
    pub(crate) decode_family: u32,
    pub(crate) encode_family: Option<u32>,
    /// A family with graphics, compute and transfer: reading frames
    /// back, and libplacebo.
    pub(crate) general_family: u32,
    /// The codec operations the two families offer together.
    pub(crate) operations: vk::VideoCodecOperationFlagsKHR,
    /// The device's extensions: only these may be enabled.
    pub(crate) extensions: Vec<vk::ExtensionName>,
    discrete: bool,
}

impl DeviceChoice {
    /// The device offering the most codec operations (a discrete GPU on
    /// a tie).
    pub(crate) fn choose(instance: &Instance) -> Result<Self, GpuError> {
        use vulkanalia::vk::InstanceV1_0;

        // SAFETY: `instance` is a live instance.
        let devices =
            unsafe { instance.enumerate_physical_devices() }.map_err(|code| GpuError::Vulkan {
                call: "vkEnumeratePhysicalDevices",
                code: code.to_string(),
            })?;
        let mut best: Option<Self> = None;
        let mut switched_off: Option<GpuError> = None;
        for physical in devices {
            let candidate = match Self::inspect(instance, physical)? {
                Inspection::Usable(candidate) => candidate,
                Inspection::SwitchedOff(error) => {
                    switched_off.get_or_insert(error);
                    continue;
                }
                Inspection::Unusable => continue,
            };
            let rank = |choice: &Self| (choice.operations.bits().count_ones(), choice.discrete);
            if best
                .as_ref()
                .is_none_or(|best| rank(&candidate) > rank(best))
            {
                best = Some(candidate);
            }
        }
        best.ok_or(switched_off.unwrap_or(GpuError::NoVideoDevice))
    }

    /// `physical` as a candidate, if it has Vulkan 1.3 and a decode queue.
    fn inspect(instance: &Instance, physical: vk::PhysicalDevice) -> Result<Inspection, GpuError> {
        use vulkanalia::vk::HasBuilder;
        use vulkanalia::vk::InstanceV1_0;
        use vulkanalia::vk::InstanceV1_1;

        let mut driver = vk::PhysicalDeviceDriverProperties::default();
        let mut properties = vk::PhysicalDeviceProperties2::builder().push_next(&mut driver);
        // SAFETY: `physical` belongs to `instance`; the chain lives for the
        // call.
        unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
        let basic = properties.properties;
        if Version::from(basic.api_version) < NEEDED_VERSION {
            return Ok(Inspection::Unusable);
        }
        // A device without video whose driver keeps it switched off.
        let no_video = || match driver_switches::hidden_decoding(driver.driver_id) {
            Some(switch) => Inspection::SwitchedOff(GpuError::VideoSwitchedOff {
                device: basic.device_name.to_string_lossy().into_owned(),
                switch,
            }),
            None => Inspection::Unusable,
        };
        // SAFETY: `physical` belongs to `instance`.
        let extensions = unsafe { instance.enumerate_device_extension_properties(physical, None) }
            .map_err(|code| GpuError::Vulkan {
                call: "vkEnumerateDeviceExtensionProperties",
                code: code.to_string(),
            })?;
        let extensions: Vec<vk::ExtensionName> = extensions
            .iter()
            .map(|extension| extension.extension_name)
            .collect();
        if !extensions.contains(&vk::KHR_VIDEO_QUEUE_EXTENSION.name) {
            return Ok(no_video());
        }
        let families = video_families(instance, physical);
        let decode = families
            .iter()
            .find(|family| family.flags.contains(vk::QueueFlags::VIDEO_DECODE_KHR));
        let Some(decode) = decode else {
            return Ok(no_video());
        };
        let encode = families
            .iter()
            .find(|family| family.flags.contains(vk::QueueFlags::VIDEO_ENCODE_KHR));
        let general_flags =
            vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE | vk::QueueFlags::TRANSFER;
        let general = families
            .iter()
            .find(|family| family.flags.contains(general_flags));
        let Some(general) = general else {
            return Ok(Inspection::Unusable);
        };
        let mut operations = decode.operations;
        if let Some(encode) = encode {
            operations |= encode.operations;
        }
        Ok(Inspection::Usable(Self {
            physical,
            device_name: basic.device_name.to_string_lossy().into_owned(),
            driver: format!(
                "{} {}",
                driver.driver_name.to_string_lossy(),
                driver.driver_info.to_string_lossy()
            ),
            driver_id: driver.driver_id,
            decode_family: decode.index,
            encode_family: encode.map(|encode| encode.index),
            general_family: general.index,
            operations,
            extensions,
            discrete: basic.device_type == vk::PhysicalDeviceType::DISCRETE_GPU,
        }))
    }
}

/// What a device offers the pipeline.
enum Inspection {
    Usable(DeviceChoice),
    /// No video, which its driver keeps switched off.
    SwitchedOff(GpuError),
    Unusable,
}

/// A queue family with the codec operations it offers.
struct VideoFamily {
    index: u32,
    flags: vk::QueueFlags,
    operations: vk::VideoCodecOperationFlagsKHR,
}

/// The queue families of `physical` with their video properties
/// (vulkanalia's wrapper of `vkGetPhysicalDeviceQueueFamilyProperties2`
/// takes no chain, so this calls the command itself).
fn video_families(instance: &Instance, physical: vk::PhysicalDevice) -> Vec<VideoFamily> {
    use vulkanalia::vk::InstanceV1_0;

    // SAFETY: `physical` belongs to `instance`.
    let count = unsafe { instance.get_physical_device_queue_family_properties(physical) }.len();
    let mut video = vec![vk::QueueFamilyVideoPropertiesKHR::default(); count];
    let mut families: Vec<vk::QueueFamilyProperties2> = Vec::with_capacity(count);
    for entry in &mut video {
        families.push(vk::QueueFamilyProperties2 {
            next: std::ptr::from_mut(entry).cast::<c_void>(),
            ..Default::default()
        });
    }
    let mut written = u32::try_from(count).expect("a device has few queue families");
    // SAFETY: `families` holds `written` initialised structures, each
    // chained to its own element of `video`, which outlives the call and
    // is not moved; the device supports VK_KHR_video_queue (checked by the
    // caller), so the chained structure is valid.
    unsafe {
        (instance
            .commands()
            .get_physical_device_queue_family_properties2)(
            physical,
            &mut written,
            families.as_mut_ptr(),
        );
    }
    let mut result = Vec::new();
    for (index, (family, video)) in families.iter().zip(&video).enumerate() {
        if index >= usize::try_from(written).unwrap_or(usize::MAX) {
            break;
        }
        result.push(VideoFamily {
            index: u32::try_from(index).expect("fewer families than u32::MAX"),
            flags: family.queue_family_properties.queue_flags,
            operations: video.video_codec_operations,
        });
    }
    result
}
