//! `GpuError`: why the GPU pipeline is not available or failed.

/// Why the GPU pipeline is unavailable, or the Vulkan call that failed.
#[derive(Debug, thiserror::Error)]
pub enum GpuError {
    /// The build left the `vulkan` feature out.
    #[error("the GPU pipeline was not built in (cargo feature `vulkan`)")]
    NotBuiltIn,
    /// The Vulkan loader library could not be opened.
    #[error("no Vulkan loader: {0}")]
    NoLoader(String),
    /// The loader or device implements an older Vulkan than the pipeline
    /// needs.
    #[error("Vulkan {found} is older than the {needed} the GPU pipeline needs")]
    VersionTooOld { found: String, needed: String },
    /// No device has a queue that decodes video.
    #[error("no Vulkan device decodes video (VK_KHR_video_decode_queue)")]
    NoVideoDevice,
    /// A Vulkan call failed.
    #[error("{call} failed: {code}")]
    Vulkan { call: &'static str, code: String },
}
