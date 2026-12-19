//! The environment GPU drivers read when they load, set from the
//! configuration: `IntelVulkanVideo` sets Mesa ANV's `ANV_DEBUG` video
//! words (docs/pitfalls.md).

use foxden_api::TranscodingOptions;
use foxden_gpu::anv_debug;

/// Adds the video words to `ANV_DEBUG` when `transcoding` turns on
/// `IntelVulkanVideo`; returns the value set. Called before any thread
/// starts: Mesa reads the variable when the GPU probe creates the
/// process's first Vulkan instance.
#[expect(
    unsafe_code,
    reason = "setting a variable is unsafe while other threads may read the environment"
)]
pub fn apply(transcoding: &TranscodingOptions) -> Option<String> {
    if !transcoding.intel_vulkan_video {
        return None;
    }
    let current = std::env::var(anv_debug::VARIABLE).ok();
    let value = anv_debug::with_video(current.as_deref());
    // SAFETY: `main` calls this before it starts the async runtime or
    // any other thread, so nothing reads the environment meanwhile.
    unsafe { std::env::set_var(anv_debug::VARIABLE, &value) };
    Some(value)
}
