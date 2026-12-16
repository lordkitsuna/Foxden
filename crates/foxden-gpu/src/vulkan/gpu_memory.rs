//! Device memory for one buffer or image.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::video_device::VideoDevice;

/// Allocates memory for `requirements` with the `wanted` properties.
pub(crate) fn allocate(
    device: &VideoDevice,
    requirements: vk::MemoryRequirements,
    wanted: vk::MemoryPropertyFlags,
) -> Result<vk::DeviceMemory, GpuError> {
    use vulkanalia::vk::DeviceV1_0;
    use vulkanalia::vk::HasBuilder;

    let memory_type = device
        .memory_type(requirements.memory_type_bits, wanted)
        .ok_or_else(|| GpuError::NotSupported(format!("no memory type with {wanted:?}")))?;
    let info = vk::MemoryAllocateInfo::builder()
        .allocation_size(requirements.size)
        .memory_type_index(memory_type);
    // SAFETY: the memory type exists on this device; `info` lives for the
    // call.
    unsafe { device.device().allocate_memory(&info, None) }
        .map_err(|code| GpuError::vulkan("vkAllocateMemory", code))
}
