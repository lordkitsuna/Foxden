//! The Vulkan side of the pipeline (vulkanalia). Unsafe code is allowed
//! here only (ADR 0041); every block says why it is sound.

mod capability_query;
mod device_choice;
mod std_level;
mod video_device;
mod vulkan_instance;

pub use video_device::VideoDevice;
pub use video_device::probe;
