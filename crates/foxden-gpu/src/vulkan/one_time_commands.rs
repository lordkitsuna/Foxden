//! `OneTimeCommands`: record a command buffer, submit it and wait.

use vulkanalia::vk;
use vulkanalia::vk::Handle;

use crate::gpu_error::GpuError;
use crate::vulkan::video_device::Queue;
use crate::vulkan::video_device::VideoDevice;

/// A command pool with one command buffer and a fence on one queue. Each
/// round records, submits and waits before the next.
pub(crate) struct OneTimeCommands<'device> {
    device: &'device VideoDevice,
    queue: Queue,
    pool: vk::CommandPool,
    buffer: vk::CommandBuffer,
    fence: vk::Fence,
}

impl<'device> OneTimeCommands<'device> {
    pub(crate) fn new(device: &'device VideoDevice, queue: Queue) -> Result<Self, GpuError> {
        use vulkanalia::vk::DeviceV1_0;
        use vulkanalia::vk::HasBuilder;

        let raw = device.device();
        let pool_info = vk::CommandPoolCreateInfo::builder().queue_family_index(queue.family);
        // SAFETY: the family has a queue on this device.
        let pool = unsafe { raw.create_command_pool(&pool_info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateCommandPool", code))?;
        let mut this = Self {
            device,
            queue,
            pool,
            buffer: vk::CommandBuffer::null(),
            fence: vk::Fence::null(),
        };
        let buffer_info = vk::CommandBufferAllocateInfo::builder()
            .command_pool(pool)
            .level(vk::CommandBufferLevel::PRIMARY)
            .command_buffer_count(1);
        // SAFETY: `pool` was just made.
        let buffers = unsafe { raw.allocate_command_buffers(&buffer_info) }
            .map_err(|code| GpuError::vulkan("vkAllocateCommandBuffers", code))?;
        this.buffer = buffers[0];
        let fence_info = vk::FenceCreateInfo::default();
        // SAFETY: a plain fence.
        this.fence = unsafe { raw.create_fence(&fence_info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateFence", code))?;
        Ok(this)
    }

    /// Resets the pool and starts recording; returns the buffer.
    pub(crate) fn begin(&mut self) -> Result<vk::CommandBuffer, GpuError> {
        use vulkanalia::vk::DeviceV1_0;
        use vulkanalia::vk::HasBuilder;

        let raw = self.device.device();
        let info = vk::CommandBufferBeginInfo::builder()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: the previous round was waited for, so nothing in the pool
        // is pending.
        unsafe {
            raw.reset_command_pool(self.pool, vk::CommandPoolResetFlags::empty())
                .map_err(|code| GpuError::vulkan("vkResetCommandPool", code))?;
            raw.begin_command_buffer(self.buffer, &info)
                .map_err(|code| GpuError::vulkan("vkBeginCommandBuffer", code))?;
        }
        Ok(self.buffer)
    }

    /// Ends recording, submits and waits until the GPU is done.
    pub(crate) fn submit_and_wait(&mut self) -> Result<(), GpuError> {
        use vulkanalia::vk::DeviceV1_0;
        use vulkanalia::vk::HasBuilder;

        let raw = self.device.device();
        let buffers = [self.buffer];
        let submit = vk::SubmitInfo::builder().command_buffers(&buffers);
        // SAFETY: the buffer is recording (from `begin`); the fence is
        // unsignalled (reset after each round); the queue belongs to the
        // pool's family.
        unsafe {
            raw.end_command_buffer(self.buffer)
                .map_err(|code| GpuError::vulkan("vkEndCommandBuffer", code))?;
            let _queues = self.device.lock_queues();
            raw.queue_submit(self.queue.handle, &[submit], self.fence)
                .map_err(|code| GpuError::vulkan("vkQueueSubmit", code))?;
        }
        // SAFETY: the fence belongs to the device. When the wait fails,
        // waiting for the whole device makes sure nothing submitted here is
        // still running when the caller frees what it used (a lost device
        // runs nothing).
        let waited = unsafe {
            let waited = raw.wait_for_fences(&[self.fence], true, u64::MAX);
            if waited.is_err() {
                let _ = self.device.wait_idle();
            }
            waited
        };
        // SAFETY: the fence is not in use by a pending submission (waited
        // for above).
        let reset = unsafe { raw.reset_fences(&[self.fence]) };
        waited.map_err(|code| GpuError::vulkan("vkWaitForFences", code))?;
        reset.map_err(|code| GpuError::vulkan("vkResetFences", code))?;
        Ok(())
    }
}

impl Drop for OneTimeCommands<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;

        let raw = self.device.device();
        // SAFETY: every submission was waited for; destroying the pool
        // frees its buffer; null handles are ignored.
        unsafe {
            raw.destroy_fence(self.fence, None);
            raw.destroy_command_pool(self.pool, None);
        }
    }
}
