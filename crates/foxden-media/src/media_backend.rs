//! `MediaBackend`: something that can carry out an encoding job (docs/architecture.md
//! section 1). Each backend says per job whether it takes it or why not;
//! `BackendChain` asks them in order: the native remuxer, the GPU
//! pipeline (`GpuBackend`, Phase 16) and the ffmpeg subprocess.

use std::fmt;
use std::path::PathBuf;

use crate::encoding_job::EncodingJob;
use crate::remux_source::RemuxSource;
use crate::transcoding_job::TranscodingJobKind;

/// Which backend took a job, for the caller to run it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BackendKind {
    /// Native HLS packaging of copied streams (`RemuxSource`).
    NativeRemux,
    /// The Vulkan Video pipeline (foxden-gpu).
    Gpu,
    /// A jellyfin-ffmpeg subprocess.
    Ffmpeg,
}

impl BackendKind {
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::NativeRemux => "native remux",
            Self::Gpu => "GPU",
            Self::Ffmpeg => "ffmpeg",
        }
    }
}

impl fmt::Display for BackendKind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// A backend's answer for one job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackendVerdict {
    Accept,
    /// Why not, for the logs ("why did this use ffmpeg?").
    Decline(String),
}

/// A backend in the chain.
pub trait MediaBackend: fmt::Debug + Send + Sync {
    fn kind(&self) -> BackendKind;

    /// Whether this backend can carry out `job`.
    fn can_handle(&self, job: &EncodingJob) -> BackendVerdict;
}

/// The native remuxer: jobs that copy every stream it can package.
#[derive(Debug, Clone, Copy, Default)]
pub struct NativeRemux;

impl MediaBackend for NativeRemux {
    fn kind(&self) -> BackendKind {
        BackendKind::NativeRemux
    }

    fn can_handle(&self, job: &EncodingJob) -> BackendVerdict {
        if job.transcoding == TranscodingJobKind::Progressive {
            return BackendVerdict::Decline(
                "progressive streams are made by ffmpeg (the native remux writes HLS segments)"
                    .to_owned(),
            );
        }
        match RemuxSource::check(job) {
            Ok(()) => BackendVerdict::Accept,
            Err(reason) => BackendVerdict::Decline(reason),
        }
    }
}

/// The jellyfin-ffmpeg subprocess: every job, when a binary was found.
#[derive(Debug, Clone, Default)]
pub struct FfmpegBackend {
    binary: Option<PathBuf>,
}

impl FfmpegBackend {
    /// The backend running `binary` (`None` when no ffmpeg was found).
    #[must_use]
    pub fn new(binary: Option<PathBuf>) -> Self {
        Self { binary }
    }
}

impl MediaBackend for FfmpegBackend {
    fn kind(&self) -> BackendKind {
        BackendKind::Ffmpeg
    }

    fn can_handle(&self, _job: &EncodingJob) -> BackendVerdict {
        match &self.binary {
            Some(_) => BackendVerdict::Accept,
            None => BackendVerdict::Decline("no ffmpeg binary was found".to_owned()),
        }
    }
}
