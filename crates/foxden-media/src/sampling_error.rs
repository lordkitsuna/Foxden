//! `SamplingError`: why a video's sampled pictures (trickplay sheets,
//! chapter pictures) could not be made.

use foxden_images::ProcessError;

use crate::ffmpeg_frame_sampler::FrameSampleError;

/// Why no pictures were made.
#[derive(Debug, thiserror::Error)]
pub enum SamplingError {
    /// The file cannot be read natively.
    #[error("cannot probe the file: {0}")]
    Probe(String),
    /// The stream asked for is not a video with a size.
    #[error("the file has no video stream {0} with a size")]
    NoVideo(usize),
    /// The file has no duration to divide.
    #[error("the video has no duration")]
    NoDuration,
    /// The GPU did not take the file and there is no ffmpeg.
    #[error("no GPU or ffmpeg to decode the video")]
    NoBackend,
    /// ffmpeg failed.
    #[error(transparent)]
    Ffmpeg(#[from] FrameSampleError),
    /// The thread taking the pictures stopped (it panicked).
    #[error("the pictures were not finished: {0}")]
    Stopped(String),
    /// A picture could not be encoded.
    #[error("cannot encode a picture: {0}")]
    Encode(#[from] ProcessError),
}
