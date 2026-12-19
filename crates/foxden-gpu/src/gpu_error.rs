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
    /// No device decodes video, and a device's driver keeps it switched
    /// off (`switch` says how to turn it on).
    #[error("no Vulkan device decodes video: {device} has it switched off ({switch})")]
    VideoSwitchedOff {
        device: String,
        switch: &'static str,
    },
    /// A Vulkan call failed.
    #[error("{call} failed: {code}")]
    Vulkan { call: &'static str, code: String },
    /// The device cannot do what this job needs (a profile, a size, a
    /// memory type).
    #[error("not supported by the GPU: {0}")]
    NotSupported(String),
    /// A picture handed to a decoder breaks what the stream state
    /// guarantees (a bug in the caller).
    #[error("invalid picture for the GPU decoder: {0}")]
    InvalidPicture(String),
    /// A libplacebo call failed (libplacebo logs why).
    #[error("{call} failed (libplacebo)")]
    Placebo { call: &'static str },
}
