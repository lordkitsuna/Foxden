//! `BackendChain`: the backends in order (native, GPU, ffmpeg) and
//! the `Transcoding.FallbackPolicy` setting (docs/architecture.md section 1): with `Fail`
//! the ffmpeg backend is left out, so a job no native backend takes is
//! refused with the reasons.

use std::path::PathBuf;
use std::str::FromStr;

use crate::encoding_job::EncoderOptions;
use crate::encoding_job::EncodingJob;
use crate::gpu_backend::GpuAvailability;
use crate::gpu_backend::GpuBackend;
use crate::media_backend::BackendKind;
use crate::media_backend::BackendVerdict;
use crate::media_backend::FfmpegBackend;
use crate::media_backend::MediaBackend;
use crate::media_backend::NativeRemux;
use crate::transcoding_job::TranscodingJobKind;

/// What happens to a job no native backend takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum FallbackPolicy {
    /// jellyfin-ffmpeg runs it (the default).
    #[default]
    Ffmpeg,
    /// It is refused (opt-in, administrators only).
    Fail,
}

impl FallbackPolicy {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ffmpeg => "Ffmpeg",
            Self::Fail => "Fail",
        }
    }
}

/// The text is not a fallback policy.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("unknown fallback policy {0}")]
pub struct UnknownFallbackPolicy(String);

impl FromStr for FallbackPolicy {
    type Err = UnknownFallbackPolicy;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.eq_ignore_ascii_case("Ffmpeg") {
            Ok(Self::Ffmpeg)
        } else if text.eq_ignore_ascii_case("Fail") {
            Ok(Self::Fail)
        } else {
            Err(UnknownFallbackPolicy(text.to_owned()))
        }
    }
}

/// A backend that declined a job, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decline {
    pub backend: BackendKind,
    pub reason: String,
}

/// The chain's answer: the backend that takes the job, if any, and the
/// declines before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub chosen: Option<BackendKind>,
    pub declines: Vec<Decline>,
}

/// The backends in the order they are asked.
#[derive(Debug)]
pub struct BackendChain {
    backends: Vec<Box<dyn MediaBackend>>,
}

impl BackendChain {
    /// The chain for `policy`, with the GPU and the ffmpeg `binary` found
    /// at startup.
    #[must_use]
    pub fn new(policy: FallbackPolicy, gpu: GpuAvailability, binary: Option<PathBuf>) -> Self {
        let mut backends: Vec<Box<dyn MediaBackend>> =
            vec![Box::new(NativeRemux), Box::new(GpuBackend::new(gpu))];
        if policy == FallbackPolicy::Ffmpeg {
            backends.push(Box::new(FfmpegBackend::new(binary)));
        }
        Self { backends }
    }

    /// The first backend that takes `job`.
    #[must_use]
    pub fn select(&self, job: &EncodingJob) -> Selection {
        let mut declines = Vec::new();
        for backend in &self.backends {
            match backend.can_handle(job) {
                BackendVerdict::Accept => {
                    return Selection {
                        chosen: Some(backend.kind()),
                        declines,
                    };
                }
                BackendVerdict::Decline(reason) => declines.push(Decline {
                    backend: backend.kind(),
                    reason,
                }),
            }
        }
        Selection {
            chosen: None,
            declines,
        }
    }

    /// Whether ffmpeg is in the chain and takes `job`: where a GPU
    /// playback goes when the GPU cannot open it.
    #[must_use]
    pub fn ffmpeg_takes(&self, job: &EncodingJob) -> bool {
        self.backends.iter().any(|backend| {
            backend.kind() == BackendKind::Ffmpeg
                && backend.can_handle(job) == BackendVerdict::Accept
        })
    }

    /// `job`, or the same playback in a later video codec of the client's
    /// that the GPU pipeline takes when it does not take the first: the
    /// client's order among the codecs the GPU encodes for this source,
    /// then among those only ffmpeg does (user decision 2026-12-19).
    /// Only codecs `encoders` allows are tried; `with_first(codec)`
    /// builds the job again with `codec` asked for first. Every request
    /// of a playback (master playlist, segments) builds its job this way,
    /// so they agree on the codec.
    #[must_use]
    pub fn prefer_gpu(
        &self,
        job: EncodingJob,
        encoders: EncoderOptions,
        with_first: impl Fn(&str) -> EncodingJob,
    ) -> EncodingJob {
        let transcodes_video = job.is_video_request
            && job.transcoding == TranscodingJobKind::Hls
            && job.video_stream.is_some()
            && !job.copies_video();
        if !transcodes_video || self.select(&job).chosen == Some(BackendKind::Gpu) {
            return job;
        }
        let first = job.output_video_codec.clone().unwrap_or_default();
        for codec in &job.supported_video_codecs {
            if codec.eq_ignore_ascii_case(&first) || !encoders.allows_video(codec) {
                continue;
            }
            let other = with_first(codec);
            let in_codec = other
                .output_video_codec
                .as_deref()
                .is_some_and(|output| output.eq_ignore_ascii_case(codec));
            if in_codec && self.select(&other).chosen == Some(BackendKind::Gpu) {
                return other;
            }
        }
        job
    }
}
