//! `probe` for builds without the `vulkan` feature.

use crate::gpu_capabilities::GpuCapabilities;
use crate::gpu_error::GpuError;

/// Always `GpuError::NotBuiltIn`.
///
/// # Errors
/// Always.
pub fn probe() -> Result<GpuCapabilities, GpuError> {
    Err(GpuError::NotBuiltIn)
}
