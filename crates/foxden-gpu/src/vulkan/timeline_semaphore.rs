//! `TimelineSemaphore`: a timeline semaphore the host waits on.

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::video_device::VideoDevice;

pub(crate) struct TimelineSemaphore<'device> {
    device: &'device VideoDevice,
    semaphore: vk::Semaphore,
}

impl<'device> TimelineSemaphore<'device> {
    pub(crate) fn new(device: &'device VideoDevice) -> Result<Self, GpuError> {
        use vulkanalia::vk::DeviceV1_0;

        let mut kind = vk::SemaphoreTypeCreateInfo {
            semaphore_type: vk::SemaphoreType::TIMELINE,
            initial_value: 0,
            ..Default::default()
        };
        let info = vk::SemaphoreCreateInfo {
            next: (&raw mut kind).cast(),
            ..Default::default()
        };
        // SAFETY: timeline semaphores are enabled on the device; `info`
        // and its chain live for the call.
        let semaphore = unsafe { device.device().create_semaphore(&info, None) }
            .map_err(|code| GpuError::vulkan("vkCreateSemaphore", code))?;
        Ok(Self { device, semaphore })
    }

    pub(crate) fn handle(&self) -> vk::Semaphore {
        self.semaphore
    }

    /// Waits until the semaphore reaches `value`.
    pub(crate) fn wait(&self, value: u64) -> Result<(), GpuError> {
        use vulkanalia::vk::DeviceV1_2;
        use vulkanalia::vk::HasBuilder;

        let semaphores = [self.semaphore];
        let values = [value];
        let info = vk::SemaphoreWaitInfo::builder()
            .semaphores(&semaphores)
            .values(&values);
        // SAFETY: the semaphore is a live timeline semaphore of the device.
        unsafe { self.device.device().wait_semaphores(&info, u64::MAX) }
            .map(|_success| ())
            .map_err(|code| GpuError::vulkan("vkWaitSemaphores", code))
    }
}

impl Drop for TimelineSemaphore<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;

        // SAFETY: the owner waited for every signal it asked for; a
        // signal still pending (after a failed wait) is waited for here.
        unsafe {
            let _ = self.device.wait_idle();
            self.device.device().destroy_semaphore(self.semaphore, None);
        }
    }
}
