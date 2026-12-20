//! `GpuBackend`: the GPU pipeline (Phase 16, foxden-gpu) in the backend
//! chain, between the native remuxer and ffmpeg. It takes the HLS jobs
//! `GpuTranscode` makes (ADR 0047) when the device found at startup
//! decodes the source and encodes the output at their sizes.

use foxden_gpu::CodecDirection;
use foxden_gpu::CodecProfile;
use foxden_gpu::Extent;
use foxden_gpu::GpuCapabilities;

use crate::encoding_job::EncodingJob;
use crate::gpu_encode_settings;
#[cfg(feature = "gpu")]
use crate::gpu_transcode::GpuTranscode;
use crate::media_backend::BackendKind;
use crate::media_backend::BackendVerdict;
use crate::media_backend::MediaBackend;
use crate::transcoding_job::TranscodingJobKind;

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

    fn can_handle(&self, job: &EncodingJob) -> BackendVerdict {
        let capabilities = match &self.availability {
            GpuAvailability::Missing(reason) => {
                return BackendVerdict::Decline(format!("no GPU pipeline: {reason}"));
            }
            GpuAvailability::Found(capabilities) => capabilities,
        };
        match check(job, capabilities) {
            Ok(()) => BackendVerdict::Accept,
            Err(reason) => {
                BackendVerdict::Decline(format!("{reason} ({})", capabilities.device_name))
            }
        }
    }
}

/// Whether the GPU pipeline transcodes `job` on the device `capabilities`
/// describe.
fn check(job: &EncodingJob, capabilities: &GpuCapabilities) -> Result<(), String> {
    if job.transcoding != TranscodingJobKind::Hls {
        return Err("the GPU pipeline makes HLS segments only".to_owned());
    }
    check_job(job)?;
    if capabilities.encode_queue_family.is_none() {
        return Err("the device does not encode".to_owned());
    }
    let video = job
        .video_stream
        .as_ref()
        .ok_or_else(|| "there is no video to transcode".to_owned())?;
    let profile = decode_profile(job)?;
    let dimension = |value: Option<i32>| u32::try_from(value.unwrap_or(0)).unwrap_or(0);
    // In 16-pixel blocks, as the device's limits are checked: H.264's
    // macroblocks, and the smallest of HEVC's and AV1's largest blocks.
    let source = Extent::new(
        dimension(video.video.width).next_multiple_of(16),
        dimension(video.video.height).next_multiple_of(16),
    );
    if !capabilities.supports(CodecDirection::Decode, profile, source) {
        return Err(format!("the device does not decode {profile} at {source}"));
    }
    let (width, height) = job
        .output_size()
        .ok_or_else(|| "no output size".to_owned())?;
    // The size encoded (made even), and in whole macroblocks.
    let picture = Extent::new(dimension(Some(width)) & !1, dimension(Some(height)) & !1);
    let output = Extent::new(
        picture.width.next_multiple_of(16),
        picture.height.next_multiple_of(16),
    );
    let encode = gpu_encode_settings::output_codec(job)?.profile();
    // AV1 frames are coded at the picture size only in whole steps of
    // the device's alignment (so already whole macroblocks); other codecs
    // crop.
    let takes = capabilities
        .find(CodecDirection::Encode, encode)
        .is_some_and(|codec| codec.fits(output) && codec.is_aligned(picture));
    if !takes {
        return Err(format!("the device does not encode {encode} at {picture}"));
    }
    Ok(())
}

/// The profile the source video is decoded with (`check_job` has
/// accepted its codec and pixel format).
fn decode_profile(job: &EncodingJob) -> Result<CodecProfile, String> {
    let video = job
        .video_stream
        .as_ref()
        .ok_or_else(|| "there is no video to transcode".to_owned())?;
    let codec = video
        .codec
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    let ten_bit = video.video.pixel_format.as_deref() == Some("yuv420p10le");
    let (eight, ten) = match codec.as_str() {
        "hevc" => (CodecProfile::HevcMain, CodecProfile::HevcMain10),
        "av1" => (CodecProfile::Av1Main, CodecProfile::Av1Main10),
        "vp9" => (CodecProfile::Vp9Profile0, CodecProfile::Vp9Profile2),
        _ => return h264_profile(video.profile.as_deref()),
    };
    Ok(if ten_bit { ten } else { eight })
}

/// The H.264 profile named by `profile`.
fn h264_profile(profile: Option<&str>) -> Result<CodecProfile, String> {
    match profile {
        Some("Baseline" | "Constrained Baseline") => Ok(CodecProfile::H264Baseline),
        Some("Main") => Ok(CodecProfile::H264Main),
        Some("High") | None => Ok(CodecProfile::H264High),
        Some(other) => Err(format!("H.264 {other} is not decoded on the GPU")),
    }
}

#[cfg(feature = "gpu")]
fn check_job(job: &EncodingJob) -> Result<(), String> {
    GpuTranscode::check(job)
}

#[cfg(not(feature = "gpu"))]
fn check_job(_job: &EncodingJob) -> Result<(), String> {
    Err("the GPU transcode path is not built in".to_owned())
}
