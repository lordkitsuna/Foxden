//! `VulkanInstance`: the Vulkan loader and an instance, destroyed on
//! drop.

use vulkanalia::Entry;
use vulkanalia::Instance;
use vulkanalia::Version;
use vulkanalia::loader::LIBRARY;
use vulkanalia::loader::LibloadingLoader;
use vulkanalia::vk;

use crate::gpu_error::GpuError;

/// The Vulkan version the pipeline is written against (synchronization2
/// and the other video prerequisites are core there).
pub(crate) const NEEDED_VERSION: Version = Version::new(1, 3, 0);

pub(crate) struct VulkanInstance {
    /// Kept so the loader library stays open while the instance lives.
    _entry: Entry,
    instance: Instance,
}

impl VulkanInstance {
    /// Opens the system's Vulkan loader and creates an instance.
    pub(crate) fn new() -> Result<Self, GpuError> {
        use vulkanalia::vk::HasBuilder;

        // SAFETY: the system Vulkan loader is a plain shared library whose
        // initialisers are safe to run; vulkanalia resolves its entry
        // points by their standard names and signatures.
        let loader = unsafe { LibloadingLoader::new(LIBRARY) }
            .map_err(|error| GpuError::NoLoader(error.to_string()))?;
        // SAFETY: as above; `vkGetInstanceProcAddr` has the signature
        // vulkanalia expects.
        let entry =
            unsafe { Entry::new(loader) }.map_err(|error| GpuError::NoLoader(error.to_string()))?;
        let version = entry.version().map_err(|code| GpuError::Vulkan {
            call: "vkEnumerateInstanceVersion",
            code: code.to_string(),
        })?;
        if version < NEEDED_VERSION {
            return Err(GpuError::VersionTooOld {
                found: version.to_string(),
                needed: NEEDED_VERSION.to_string(),
            });
        }
        let application = vk::ApplicationInfo::builder()
            .application_name(b"jellyfin-rs\0")
            .engine_name(b"jf-gpu\0")
            .api_version(u32::from(NEEDED_VERSION));
        let info = vk::InstanceCreateInfo::builder().application_info(&application);
        // SAFETY: `info` is a valid create-info chain that lives for the
        // call; no allocator is passed.
        let instance =
            unsafe { entry.create_instance(&info, None) }.map_err(|code| GpuError::Vulkan {
                call: "vkCreateInstance",
                code: code.to_string(),
            })?;
        Ok(Self {
            _entry: entry,
            instance,
        })
    }

    pub(crate) fn instance(&self) -> &Instance {
        &self.instance
    }
}

impl Drop for VulkanInstance {
    fn drop(&mut self) {
        use vulkanalia::vk::InstanceV1_0;

        // SAFETY: every device made from this instance is destroyed
        // before it (`VideoDevice` drops its device first), and the
        // instance is not used after this.
        unsafe { self.instance.destroy_instance(None) };
    }
}
