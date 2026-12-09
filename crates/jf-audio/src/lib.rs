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
mod enabled;
mod encoder_floor;
mod encoder_registry;
mod pcm_buffer;
mod pcm_decoder;
mod pcm_encoder;
pub mod signal_compare;
mod symphonia_decoder;
mod test_signal;
mod wav_file;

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
pub use decoder_floor::max_lag;
pub use decoder_registry::open_decoder;
pub use enabled::CodecDirection;
pub use enabled::FAMILIES;
pub use enabled::is_enabled;
pub use enabled::is_family_enabled;
pub use encoder_floor::BIT_RATE_TOLERANCE;
pub use encoder_floor::EncoderFloor;
pub use encoder_floor::LossyRoundTrip;
pub use encoder_floor::SNR_MARGIN_DB;
pub use encoder_floor::lossless_shortfall;
pub use encoder_floor::lossy_shortfall;
pub use encoder_registry::open_encoder;
pub use pcm_buffer::PcmBuffer;
pub use pcm_decoder::PcmDecoder;
pub use pcm_encoder::PcmEncoder;
pub use signal_compare::SignalComparison;
pub use symphonia_decoder::SymphoniaDecoder;
pub use test_signal::test_signal;
pub use wav_file::WavSamples;
pub use wav_file::read_float_wav;
pub use wav_file::write_float_wav;
pub use wav_file::write_wav;
