//! Native audio codecs behind our own traits (PLAN section 3.2), and the
//! signal comparison the conformance harness judges them with (L1,
//! ADR 0040). Demuxing stays in jf-probe; jf-media joins the two.

mod audio_codec;
mod audio_decoder;
mod audio_encoder;
mod audio_error;
mod audio_spec;
mod pcm_buffer;
pub mod signal_compare;

pub use audio_codec::AudioCodec;
pub use audio_codec::PcmEncoding;
pub use audio_decoder::AudioDecoder;
pub use audio_decoder::DecoderConfig;
pub use audio_encoder::AudioEncoder;
pub use audio_encoder::EncodedFrame;
pub use audio_encoder::EncoderConfig;
pub use audio_error::AudioError;
pub use audio_spec::AudioSpec;
pub use pcm_buffer::PcmBuffer;
pub use signal_compare::SignalComparison;
