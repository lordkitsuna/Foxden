//! `DecodeError`: why a stream cannot be decoded here.

/// The stream is broken, or uses something the GPU pipeline does not
/// decode (the job then falls through to the next backend).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DecodeError {
    /// The bitstream does not follow its specification.
    #[error("invalid stream: {0}")]
    InvalidStream(String),
    /// A valid feature the pipeline does not handle (interlacing, data
    /// partitioning, ...).
    #[error("not supported by the GPU decoder: {0}")]
    Unsupported(&'static str),
}
