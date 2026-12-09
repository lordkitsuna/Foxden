//! `AudioError`: why a codec could not do its work.

use crate::audio_codec::AudioCodec;
use crate::audio_spec::AudioSpec;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    /// No native codec handles this (the job falls through to the next
    /// backend).
    #[error("no native {codec} support")]
    Unsupported { codec: AudioCodec },
    /// The stream's setup (extra data, rate, channels) is not usable.
    #[error("bad {codec} setup: {reason}")]
    Config { codec: AudioCodec, reason: String },
    /// A packet could not be decoded.
    #[error("bad {codec} data: {reason}")]
    InvalidData { codec: AudioCodec, reason: String },
    /// Two signals to compare differ in rate or channels.
    #[error("cannot compare {candidate:?} with {reference:?}")]
    ShapeMismatch {
        reference: AudioSpec,
        candidate: AudioSpec,
    },
}
