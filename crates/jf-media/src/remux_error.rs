//! `RemuxError`: why the native remuxer cannot package a stream.

use thiserror::Error;

/// A stream the native remuxer cannot package (the job then falls through
/// to the next backend).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RemuxError {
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
}
