//! `VideoSession`: a Vulkan video session with its bound memory.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::gpu_memory;
use crate::vulkan::video_device::VideoDevice;

pub(crate) struct VideoSession<'device> {
    device: &'device VideoDevice,
    session: vk::VideoSessionKHR,
    memory: Vec<vk::DeviceMemory>,
}

impl<'device> VideoSession<'device> {
    /// Creates the session and binds the memory it asks for.
    pub(crate) fn new(
        device: &'device VideoDevice,
        info: &vk::VideoSessionCreateInfoKHR,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let raw = device.device();
        // SAFETY: `info` and its chain (profile, std header version) live
        // for the call; the queue family is the device's decode family.
        let session = unsafe { raw.create_video_session_khr(info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateVideoSessionKHR", code))?;
        let mut this = Self {
            device,
            session,
            memory: Vec::new(),
        };
        let requirements = memory_requirements(device, session)?;
        let mut binds = Vec::new();
        for requirement in &requirements {
            let memory = gpu_memory::allocate_preferring(
                device,
                requirement.memory_requirements,
                vk::MemoryPropertyFlags::empty(),
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )?;
            this.memory.push(memory);
            binds.push(vk::BindVideoSessionMemoryInfoKHR {
                memory_bind_index: requirement.memory_bind_index,
                memory,
                memory_offset: 0,
                memory_size: requirement.memory_requirements.size,
                ..Default::default()
            });
        }
        // SAFETY: each bind index is bound once, to memory of its size.
        unsafe { raw.bind_video_session_memory_khr(session, &binds) }
            .map_err(|code| GpuError::vulkan("vkBindVideoSessionMemoryKHR", code))?;
        Ok(this)
    }

    pub(crate) fn session(&self) -> vk::VideoSessionKHR {
        self.session
    }
}

/// What the session needs bound. vulkanalia's wrapper hands the driver
/// uninitialised structures (no `sType`), so this calls the command.
fn memory_requirements(
    device: &VideoDevice,
    session: vk::VideoSessionKHR,
) -> Result<Vec<vk::VideoSessionMemoryRequirementsKHR>, GpuError> {
    use vulkanalia::vk::DeviceV1_0;

    let raw = device.device();
    let command = raw.commands().get_video_session_memory_requirements_khr;
    let mut count = 0_u32;
    // SAFETY: `session` is live; a null array asks for the count.
    let result = unsafe { command(raw.handle(), session, &mut count, std::ptr::null_mut()) };
    if result != vk::Result::SUCCESS {
        return Err(GpuError::vulkan(
            "vkGetVideoSessionMemoryRequirementsKHR",
            result.into(),
        ));
    }
    let mut requirements = vec![vk::VideoSessionMemoryRequirementsKHR::default(); count as usize];
    // SAFETY: the array holds `count` initialised structures.
    let result = unsafe { command(raw.handle(), session, &mut count, requirements.as_mut_ptr()) };
    if result != vk::Result::SUCCESS {
        return Err(GpuError::vulkan(
            "vkGetVideoSessionMemoryRequirementsKHR",
            result.into(),
        ));
    }
    requirements.truncate(count as usize);
    Ok(requirements)
}

impl Drop for VideoSession<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;
        use vulkanalia::vk::KhrVideoQueueExtensionDeviceCommands;

        let raw = self.device.device();
        // SAFETY: the owner waited for all work using the session and
        // destroyed its parameters objects first.
        unsafe {
            raw.destroy_video_session_khr(self.session, None);
            for memory in &self.memory {
                raw.free_memory(*memory, None);
            }
        }
    }
}
