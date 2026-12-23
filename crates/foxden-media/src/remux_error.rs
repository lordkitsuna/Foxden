//! `RemuxError`: why the native remuxer cannot package a stream.

use thiserror::Error;

/// A stream the native remuxer cannot package (the job then falls through
/// to the next backend).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RemuxError {
    #[error("the {0} container is not demuxed natively")]
    UnsupportedContainer(String),
    #[error("reading the source failed: {0}")]
    Read(String),
    #[error("the source has no stream to package")]
    NoStreams,
    #[error("stream {0} is in a file of its own")]
    ExternalStream(i32),
    #[error("segment {0} is not in the playlist")]
    NoSegment(usize),
    #[error("codec {0} is not packaged natively")]
    UnsupportedCodec(String),
    #[error("the {0} stream has no usable codec configuration")]
    MissingConfig(String),
    #[error("the {codec} stream's {field} is unsupported: {value}")]
    UnsupportedValue {
        codec: String,
        field: &'static str,
        value: String,
    },
    /// The GPU pipeline failed (decoding, scaling or encoding).
    #[error("the GPU pipeline failed: {0}")]
    Gpu(String),
    /// An output file could not be written.
    #[error("writing the output failed: {0}")]
    Write(String),
    /// Decoding, mixing or encoding the audio failed.
    #[error("the audio transcode failed: {0}")]
    Audio(String),
}

impl RemuxError {
    /// A read failure, keeping the cause's text.
    pub fn read(error: impl std::fmt::Display) -> Self {
        Self::Read(error.to_string())
    }
}
