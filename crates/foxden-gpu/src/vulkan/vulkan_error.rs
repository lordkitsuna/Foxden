//! `GpuError::vulkan`: the error for a failed Vulkan call (and from a
//! failed libplacebo call).

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;

use foxden_placebo_sys::PlaceboError;
use vulkanalia::vk;

use crate::gpu_error::GpuError;

impl GpuError {
    /// `call` answered `code`.
    pub(crate) fn vulkan(call: &'static str, code: vk::ErrorCode) -> Self {
        if code == vk::ErrorCode::DEVICE_LOST {
            record_device_loss();
        }
        Self::Vulkan {
            call,
            code: code.to_string(),
        }
    }
}

impl From<PlaceboError> for GpuError {
    fn from(error: PlaceboError) -> Self {
        Self::Placebo { call: error.call }
    }
}

/// Device losses seen in this process (`VK_ERROR_DEVICE_LOST`, or
/// libplacebo finding its GPU failed).
static DEVICE_LOSSES: AtomicU64 = AtomicU64::new(0);

/// Counts a device loss found by other means than a Vulkan result (a
/// caller that knows the device is gone).
pub fn record_device_loss() {
    DEVICE_LOSSES.fetch_add(1, Ordering::Relaxed);
}

/// How many times this process saw the GPU device lost: a device opened
/// before the count last moved is gone for good and must be opened again
/// (a driver reset after a hang, power management).
#[must_use]
pub fn device_losses() -> u64 {
    DEVICE_LOSSES.load(Ordering::Relaxed)
}
