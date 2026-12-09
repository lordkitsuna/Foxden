//! `GpuBackend`: the GPU pipeline (Phase 16, jf-gpu) in the backend
//! chain, between the native remuxer and ffmpeg. It knows the device
//! found at startup and declines every job until it can transcode
//! (P16.5), so the logs say what the GPU would have offered.

use jf_gpu::GpuCapabilities;

use crate::encoding_job::EncodingJob;
use crate::media_backend::BackendKind;
use crate::media_backend::BackendVerdict;
use crate::media_backend::MediaBackend;

/// What the startup probe found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuAvailability {
    /// A Vulkan Video device and its capabilities.
    Found(GpuCapabilities),
    /// None, and why (no loader, no video queue, not built in, ...).
    Missing(String),
}

/// The GPU pipeline as a backend.
#[derive(Debug, Clone)]
pub struct GpuBackend {
    availability: GpuAvailability,
}

impl GpuBackend {
    /// The backend for what the startup probe found.
    #[must_use]
    pub fn new(availability: GpuAvailability) -> Self {
        Self { availability }
    }
}

impl MediaBackend for GpuBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Gpu
    }

    fn can_handle(&self, _job: &EncodingJob) -> BackendVerdict {
        BackendVerdict::Decline(match &self.availability {
            GpuAvailability::Missing(reason) => format!("no GPU pipeline: {reason}"),
            GpuAvailability::Found(capabilities) => format!(
                "the GPU pipeline does not transcode yet ({})",
                capabilities.device_name
            ),
        })
    }
}
