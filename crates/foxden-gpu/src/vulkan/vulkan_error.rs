//! `GpuError::vulkan`: the error for a failed Vulkan call (and from a
//! failed libplacebo call).

use foxden_placebo_sys::PlaceboError;
use vulkanalia::vk;

use crate::gpu_error::GpuError;

impl GpuError {
    /// `call` answered `code`.
    pub(crate) fn vulkan(call: &'static str, code: vk::ErrorCode) -> Self {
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
