//! `TimelineSemaphore`: a timeline semaphore the host waits on.

use std::cell::Cell;

use vulkanalia::vk;

use crate::gpu_error::GpuError;
use crate::vulkan::video_device::VideoDevice;

pub(crate) struct TimelineSemaphore<'device> {
    device: &'device VideoDevice,
    semaphore: vk::Semaphore,
    /// The highest value work was submitted to signal: dropping waits
    /// for it, not for the whole device.
    promised: Cell<u64>,
}

/// How long a drop waits for the promised signal before waiting for the
/// whole device instead (a hung submission).
const DROP_WAIT_NANOS: u64 = 5_000_000_000;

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
        Ok(Self {
            device,
            semaphore,
            promised: Cell::new(0),
        })
    }

    pub(crate) fn handle(&self) -> vk::Semaphore {
        self.semaphore
    }

    /// Work was submitted that signals `value`.
    pub(crate) fn promise(&self, value: u64) {
        self.promised.set(self.promised.get().max(value));
    }

    /// Waits until the semaphore reaches `value`.
    pub(crate) fn wait(&self, value: u64) -> Result<(), GpuError> {
        self.wait_for(value, u64::MAX).map(|_reached| ())
    }

    /// Waits up to `timeout_nanos` for `value`; whether it was reached.
    fn wait_for(&self, value: u64, timeout_nanos: u64) -> Result<bool, GpuError> {
        use vulkanalia::vk::DeviceV1_2;
        use vulkanalia::vk::HasBuilder;

        let semaphores = [self.semaphore];
        let values = [value];
        let info = vk::SemaphoreWaitInfo::builder()
            .semaphores(&semaphores)
            .values(&values);
        // SAFETY: the semaphore is a live timeline semaphore of the device.
        match unsafe { self.device.device().wait_semaphores(&info, timeout_nanos) } {
            Ok(code) => Ok(code == vk::SuccessCode::SUCCESS),
            Err(code) => Err(GpuError::vulkan("vkWaitSemaphores", code)),
        }
    }
}

impl Drop for TimelineSemaphore<'_> {
    fn drop(&mut self) {
        use vulkanalia::vk::DeviceV1_0;

        // A signal still pending (after a failed wait) is waited for: the
        // semaphore's own, not the whole device's under the queue lock,
        // which stalled every other job's submissions. Only a signal that
        // does not come in time falls back to the device.
        if !matches!(
            self.wait_for(self.promised.get(), DROP_WAIT_NANOS),
            Ok(true)
        ) {
            let _ = self.device.wait_idle();
        }
        // SAFETY: nothing signals or waits on the semaphore any more.
        unsafe { self.device.device().destroy_semaphore(self.semaphore, None) };
    }
}
