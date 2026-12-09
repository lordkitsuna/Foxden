//! Native audio codecs behind our own traits (PLAN section 3.2), and the
//! signal comparison the conformance harness judges them with (L1,
//! ADR 0040). Demuxing stays in jf-probe; jf-media joins the two.

mod audio_codec;
mod audio_decoder;
mod audio_encoder;
mod audio_error;
mod audio_spec;
mod decoder_floor;
mod decoder_registry;
mod float_wav;
mod pcm_buffer;
mod pcm_decoder;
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
pub use decoder_floor::DecoderFloor;
pub use decoder_floor::LOSSY_SNR_DB;
pub use decoder_floor::max_frame_length;
pub use decoder_registry::open_decoder;
pub use float_wav::read_float_wav;
pub use pcm_buffer::PcmBuffer;
pub use pcm_decoder::PcmDecoder;
pub use signal_compare::SignalComparison;
