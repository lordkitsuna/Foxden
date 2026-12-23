//! `GpuBuffer`: a buffer with its own memory, mapped when the host
//! reads or writes it.

use vulkanalia::vk;
use vulkanalia::vk::Handle;

use crate::gpu_error::GpuError;
use crate::vulkan::gpu_memory;
use crate::vulkan::video_device::VideoDevice;

/// A host-visible, coherent buffer, mapped for its whole life.
pub(crate) struct GpuBuffer<'device> {
    device: &'device VideoDevice,
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    mapped: *mut u8,
    size: usize,
}

impl<'device> GpuBuffer<'device> {
    /// A mapped buffer of `size` bytes for `usage`; video buffers name
    /// their profiles.
    pub(crate) fn new_mapped(
        device: &'device VideoDevice,
        size: usize,
        usage: vk::BufferUsageFlags,
        profiles: Option<&vk::VideoProfileListInfoKHR>,
    ) -> Result<Self, GpuError> {
        use vulkanalia::vk::DeviceV1_0;

        let info = vk::BufferCreateInfo {
            next: profiles.map_or(std::ptr::null(), |profiles| (&raw const *profiles).cast()),
            size: size as vk::DeviceSize,
            usage,
            sharing_mode: vk::SharingMode::EXCLUSIVE,
            ..Default::default()
        };
        let raw = device.device();
        // SAFETY: `info` is well-formed; the profile list it may point to
        // is borrowed for the call.
        let buffer = unsafe { raw.create_buffer(&info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateBuffer", code))?;
        let mut this = Self {
            device,
            buffer,
            memory: vk::DeviceMemory::null(),
            mapped: std::ptr::null_mut(),
            size,
        };
        // SAFETY: `buffer` was just made on this device.
        let requirements = unsafe { raw.get_buffer_memory_requirements(buffer) };
        let wanted = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        // Buffers the host reads (readbacks, encoded output) go faster in
        // cached memory; those it writes are fine write-combined.
        let host_reads = usage.intersects(
            vk::BufferUsageFlags::TRANSFER_DST | vk::BufferUsageFlags::VIDEO_ENCODE_DST_KHR,
        );
        let preferred = if host_reads {
            vk::MemoryPropertyFlags::HOST_CACHED
        } else {
            vk::MemoryPropertyFlags::empty()
        };
        this.memory = gpu_memory::allocate_preferring(device, requirements, wanted, preferred)?;
        // SAFETY: the memory fits the buffer's requirements and is bound
        // once; mapping the whole of host-visible memory is allowed.
        unsafe {
            raw.bind_buffer_memory(buffer, this.memory, 0)
                .map_err(|code| GpuError::vulkan("vkBindBufferMemory", code))?;
            let mapped = raw
                .map_memory(this.memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                .map_err(|code| GpuError::vulkan("vkMapMemory", code))?;
            this.mapped = mapped.cast::<u8>();
        }
        Ok(this)
    }

    pub(crate) fn buffer(&self) -> vk::Buffer {
        self.buffer
    }

    pub(crate) fn size(&self) -> usize {
        self.size
    }

    /// The buffer's bytes.
    ///
    /// # Safety
    /// No GPU work that writes the buffer may be pending.
    pub(crate) unsafe fn bytes(&self) -> &[u8] {
        // SAFETY: `mapped` points to `size` mapped, coherent bytes for the
        // buffer's whole life; the caller rules out concurrent GPU writes.
        unsafe { std::slice::from_raw_parts(self.mapped, self.size) }
    }

    /// The buffer's bytes, to write.
    ///
    /// # Safety
    /// No GPU work that uses the buffer may be pending.
    pub(crate) unsafe fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as `bytes`; `&mut self` makes the borrow unique and the
        // caller rules out GPU reads.
        unsafe { std::slice::from_raw_parts_mut(self.mapped, self.size) }
    }
}

impl Drop for GpuBuffer<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;

        let raw = self.device.device();
        // SAFETY: the owner waits for the GPU work using the buffer before
        // dropping it; freeing memory unmaps it.
        unsafe {
            raw.destroy_buffer(self.buffer, None);
            if !self.memory.is_null() {
                raw.free_memory(self.memory, None);
            }
        }
    }
}
