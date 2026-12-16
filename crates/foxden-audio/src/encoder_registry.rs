//! The native encoders by codec: one line per wrapped codec.

use crate::audio_codec::AudioCodec;
use crate::audio_encoder::AudioEncoder;
use crate::audio_encoder::EncoderConfig;
use crate::audio_error::AudioError;
use crate::flac_encoder::FlacEncoder;
use crate::native_aac_encoder::NativeAacEncoder;
use crate::native_opus_encoder::NativeOpusEncoder;
use crate::pcm_encoder::PcmEncoder;

/// A native encoder for `config`'s codec.
///
/// # Errors
///
/// `AudioError::Unsupported` when no native encoder makes the codec, or
/// the encoder's own error when the setup is unusable.
pub fn open_encoder(config: &EncoderConfig) -> Result<Box<dyn AudioEncoder>, AudioError> {
    match config.codec {
        AudioCodec::Pcm(_) => Ok(Box::new(PcmEncoder::try_new(config)?)),
        AudioCodec::Flac => Ok(Box::new(FlacEncoder::try_new(config)?)),
        AudioCodec::Aac => Ok(Box::new(NativeAacEncoder::try_new(config)?)),
        AudioCodec::Opus => Ok(Box::new(NativeOpusEncoder::try_new(config)?)),
        codec => Err(AudioError::Unsupported { codec }),
    }
}
