//! The native decoders by codec: one line per wrapped codec, so the rest
//! of the server never names a codec crate.

use crate::audio_codec::AudioCodec;
use crate::audio_decoder::AudioDecoder;
use crate::audio_decoder::DecoderConfig;
use crate::audio_error::AudioError;
use crate::pcm_decoder::PcmDecoder;
use crate::symphonia_decoder::SymphoniaDecoder;

/// A native decoder for `config`'s codec.
///
/// # Errors
///
/// `AudioError::Unsupported` when no native decoder handles the codec,
/// or the decoder's own error when the setup is unusable.
pub fn open_decoder(config: &DecoderConfig) -> Result<Box<dyn AudioDecoder>, AudioError> {
    match config.codec {
        AudioCodec::Pcm(_) => Ok(Box::new(PcmDecoder::try_new(config)?)),
        AudioCodec::Mp2
        | AudioCodec::Mp3
        | AudioCodec::Flac
        | AudioCodec::Alac
        | AudioCodec::Vorbis => Ok(Box::new(SymphoniaDecoder::try_new(config)?)),
        codec => Err(AudioError::Unsupported { codec }),
    }
}
