//! `PcmDecoder`: plain PCM to float samples, as ffmpeg converts them
//! (`PcmBuffer`'s scale).

use crate::audio_codec::AudioCodec;
use crate::audio_codec::PcmEncoding;
use crate::audio_decoder::AudioDecoder;
use crate::audio_decoder::DecoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// Decodes packets of one PCM encoding.
#[derive(Debug)]
pub struct PcmDecoder {
    encoding: PcmEncoding,
    spec: AudioSpec,
}

impl PcmDecoder {
    /// A decoder for `config`.
    ///
    /// # Errors
    ///
    /// When the codec is not PCM or the stream has no channels.
    pub fn try_new(config: &DecoderConfig) -> Result<Self, AudioError> {
        let AudioCodec::Pcm(encoding) = config.codec else {
            return Err(AudioError::Unsupported {
                codec: config.codec,
            });
        };
        if config.spec.channels == 0 {
            return Err(AudioError::Config {
                codec: config.codec,
                reason: "no channels".to_owned(),
            });
        }
        Ok(Self {
            encoding,
            spec: config.spec,
        })
    }
}

impl AudioDecoder for PcmDecoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Pcm(self.encoding)
    }

    fn decode(&mut self, packet: &[u8]) -> Result<PcmBuffer, AudioError> {
        let width = usize::try_from(self.encoding.bits_per_sample() / 8).unwrap_or(1);
        let frame_bytes = width * usize::from(self.spec.channels);
        if !packet.len().is_multiple_of(frame_bytes) {
            return Err(AudioError::InvalidData {
                codec: self.codec(),
                reason: format!(
                    "{} bytes are not whole {frame_bytes}-byte frames",
                    packet.len()
                ),
            });
        }
        let mut samples = Vec::with_capacity(packet.len() / width);
        for bytes in packet.chunks_exact(width) {
            samples.push(sample(self.encoding, bytes));
        }
        Ok(PcmBuffer::from_interleaved(self.spec, samples))
    }
}

/// One sample of `encoding` from its `bytes`, on ffmpeg's float scale.
fn sample(encoding: PcmEncoding, bytes: &[u8]) -> f32 {
    const S16: f32 = 1.0 / 32_768.0;
    const S32: f32 = 1.0 / 2_147_483_648.0;
    let mut word = [0_u8; 8];
    word[..bytes.len()].copy_from_slice(bytes);
    match encoding {
        PcmEncoding::U8 => (f32::from(bytes[0]) - 128.0) * (1.0 / 128.0),
        PcmEncoding::S16Le => f32::from(i16::from_le_bytes([bytes[0], bytes[1]])) * S16,
        PcmEncoding::S16Be => f32::from(i16::from_be_bytes([bytes[0], bytes[1]])) * S16,
        // 24-bit samples go through ffmpeg's s32 (shifted up 8 bits).
        PcmEncoding::S24Le => to_f32(i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]])) * S32,
        PcmEncoding::S24Be => to_f32(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], 0])) * S32,
        PcmEncoding::S32Le => {
            to_f32(i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])) * S32
        }
        PcmEncoding::S32Be => {
            to_f32(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])) * S32
        }
        PcmEncoding::F32Le => f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        PcmEncoding::F32Be => f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        PcmEncoding::F64Le => narrow(f64::from_le_bytes(word)),
        PcmEncoding::F64Be => narrow(f64::from_be_bytes(word)),
    }
}

/// An `i32` rounded to the nearest `f32`, as C's conversion does.
#[expect(
    clippy::cast_precision_loss,
    reason = "ffmpeg's s32 to flt conversion rounds the same way"
)]
fn to_f32(value: i32) -> f32 {
    value as f32
}

/// An `f64` rounded to `f32`, as ffmpeg's dbl to flt conversion does.
#[expect(clippy::cast_possible_truncation, reason = "the narrowing ffmpeg does")]
fn narrow(value: f64) -> f32 {
    value as f32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoder(encoding: PcmEncoding, channels: u16) -> PcmDecoder {
        PcmDecoder::try_new(&DecoderConfig {
            codec: AudioCodec::Pcm(encoding),
            spec: AudioSpec::new(48000, channels),
            extradata: Vec::new(),
        })
        .expect("PCM")
    }

    #[test]
    fn converts_on_ffmpegs_scale() {
        let mut s16 = decoder(PcmEncoding::S16Le, 2);
        let out = s16.decode(&[0x00, 0x80, 0xFF, 0x7F]).expect("s16");
        assert_eq!(out.samples(), &[-1.0, 32_767.0 / 32_768.0]);

        let mut s24 = decoder(PcmEncoding::S24Be, 1);
        let out = s24
            .decode(&[0x40, 0x00, 0x00, 0xFF, 0xFF, 0xFF])
            .expect("s24");
        assert_eq!(out.samples(), &[0.5, -1.0 / 8_388_608.0]);

        let mut u8_decoder = decoder(PcmEncoding::U8, 1);
        let out = u8_decoder.decode(&[0, 128, 255]).expect("u8");
        assert_eq!(out.samples(), &[-1.0, 0.0, 127.0 / 128.0]);

        let mut s32 = decoder(PcmEncoding::S32Le, 1);
        let out = s32.decode(&i32::MAX.to_le_bytes()).expect("s32");
        assert_eq!(out.samples(), &[1.0], "rounds to the nearest float");

        let mut f64_decoder = decoder(PcmEncoding::F64Be, 1);
        let out = f64_decoder.decode(&0.25_f64.to_be_bytes()).expect("f64");
        assert_eq!(out.samples(), &[0.25]);
    }

    #[test]
    fn refuses_partial_frames() {
        let mut s16 = decoder(PcmEncoding::S16Le, 2);
        assert!(matches!(
            s16.decode(&[0, 0, 0]),
            Err(AudioError::InvalidData { .. })
        ));
    }

    #[test]
    fn refuses_other_codecs() {
        let config = DecoderConfig {
            codec: AudioCodec::Flac,
            spec: AudioSpec::new(44100, 2),
            extradata: Vec::new(),
        };
        assert!(matches!(
            PcmDecoder::try_new(&config),
            Err(AudioError::Unsupported { .. })
        ));
    }
}
