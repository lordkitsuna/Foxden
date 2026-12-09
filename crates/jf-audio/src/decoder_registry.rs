//! The native decoders by codec: one line per wrapped codec, so the rest
//! of the server never names a codec crate.

use crate::audio_codec::AudioCodec;
use crate::audio_decoder::AudioDecoder;
use crate::audio_decoder::DecoderConfig;
use crate::audio_error::AudioError;
use crate::native_opus_decoder::NativeOpusDecoder;
use crate::oxideav_decoder::OxideavDecoder;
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
        AudioCodec::Opus => Ok(Box::new(NativeOpusDecoder::try_new(config)?)),
        codec if OxideavDecoder::handles(codec) => Ok(Box::new(OxideavDecoder::try_new(config)?)),
        codec if SymphoniaDecoder::handles(codec) => {
            Ok(Box::new(SymphoniaDecoder::try_new(config)?))
        }
        codec => Err(AudioError::Unsupported { codec }),
    }
}
