//! `PcmEncoder`: float samples to plain PCM, rounding and clipping as
//! ffmpeg's `flt` conversions do (the inverse of `PcmDecoder`).

use crate::audio_codec::AudioCodec;
use crate::audio_codec::PcmEncoding;
use crate::audio_encoder::AudioEncoder;
use crate::audio_encoder::EncodedFrame;
use crate::audio_encoder::EncoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// Encodes to one PCM encoding, one packet per buffer given.
#[derive(Debug)]
pub struct PcmEncoder {
    encoding: PcmEncoding,
    spec: AudioSpec,
    next_pts: i64,
}

impl PcmEncoder {
    /// An encoder for `config`.
    ///
    /// # Errors
    ///
    /// When the codec is not PCM.
    pub fn try_new(config: &EncoderConfig) -> Result<Self, AudioError> {
        let AudioCodec::Pcm(encoding) = config.codec else {
            return Err(AudioError::Unsupported {
                codec: config.codec,
            });
        };
        Ok(Self {
            encoding,
            spec: config.spec,
            next_pts: 0,
        })
    }
}

impl AudioEncoder for PcmEncoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Pcm(self.encoding)
    }

    fn extradata(&self) -> &[u8] {
        &[]
    }

    fn delay(&self) -> u32 {
        0
    }

    fn encode(&mut self, pcm: &PcmBuffer) -> Result<Vec<EncodedFrame>, AudioError> {
        if pcm.spec() != self.spec {
            return Err(AudioError::ShapeMismatch {
                reference: self.spec,
                candidate: pcm.spec(),
            });
        }
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        let width = usize::try_from(self.encoding.bits_per_sample() / 8).unwrap_or(1);
        let mut data = Vec::with_capacity(pcm.samples().len() * width);
        for sample in pcm.samples() {
            write_sample(self.encoding, *sample, &mut data);
        }
        let duration = u32::try_from(pcm.frame_count()).unwrap_or(u32::MAX);
        let frame = EncodedFrame {
            data,
            pts: self.next_pts,
            duration,
        };
        self.next_pts += i64::from(duration);
        Ok(vec![frame])
    }

    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        Ok(Vec::new())
    }
}

/// Appends `sample` in `encoding` to `out`.
fn write_sample(encoding: PcmEncoding, sample: f32, out: &mut Vec<u8>) {
    match encoding {
        PcmEncoding::U8 => {
            let value = scaled(sample, 128.0, -128.0, 127.0) + 128;
            out.push(u8::try_from(value).unwrap_or(u8::MAX));
        }
        PcmEncoding::S16Le | PcmEncoding::S16Be => {
            let value = i16::try_from(scaled(sample, 32_768.0, -32_768.0, 32_767.0)).unwrap_or(0);
            if encoding == PcmEncoding::S16Le {
                out.extend_from_slice(&value.to_le_bytes());
            } else {
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
        PcmEncoding::S24Le | PcmEncoding::S24Be | PcmEncoding::S32Le | PcmEncoding::S32Be => {
            write_wide(encoding, sample, out);
        }
        PcmEncoding::F32Le => out.extend_from_slice(&sample.to_le_bytes()),
        PcmEncoding::F32Be => out.extend_from_slice(&sample.to_be_bytes()),
        PcmEncoding::F64Le => out.extend_from_slice(&f64::from(sample).to_le_bytes()),
        PcmEncoding::F64Be => out.extend_from_slice(&f64::from(sample).to_be_bytes()),
    }
}

/// 24- and 32-bit samples: ffmpeg converts to s32 first, and its 24-bit
/// encoders keep the top three bytes.
fn write_wide(encoding: PcmEncoding, sample: f32, out: &mut Vec<u8>) {
    let full = scaled(sample, 2_147_483_648.0, -2_147_483_648.0, 2_147_483_647.0);
    let value = i32::try_from(full).unwrap_or(0);
    match encoding {
        PcmEncoding::S24Le => out.extend_from_slice(&value.to_le_bytes()[1..]),
        PcmEncoding::S24Be => out.extend_from_slice(&value.to_be_bytes()[..3]),
        PcmEncoding::S32Le => out.extend_from_slice(&value.to_le_bytes()),
        _ => out.extend_from_slice(&value.to_be_bytes()),
    }
}

/// `sample * scale`, rounded half to even (`lrintf`) and clipped to
/// `low..=high`.
fn scaled(sample: f32, scale: f64, low: f64, high: f64) -> i64 {
    let rounded = (f64::from(sample) * scale)
        .round_ties_even()
        .clamp(low, high);
    #[expect(
        clippy::cast_possible_truncation,
        reason = "clamped to the integer range"
    )]
    let value = rounded as i64;
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_decoder::AudioDecoder;
    use crate::audio_decoder::DecoderConfig;
    use crate::pcm_decoder::PcmDecoder;

    fn round_trip(encoding: PcmEncoding, samples: &[f32]) -> Vec<f32> {
        let spec = AudioSpec::new(48_000, 1);
        let codec = AudioCodec::Pcm(encoding);
        let mut encoder = PcmEncoder::try_new(&EncoderConfig {
            codec,
            spec,
            bit_rate: None,
            bits_per_sample: None,
        })
        .expect("PCM");
        let frames = encoder
            .encode(&PcmBuffer::from_interleaved(spec, samples.to_vec()))
            .expect("encodes");
        let mut decoder = PcmDecoder::try_new(&DecoderConfig {
            codec,
            spec,
            extradata: Vec::new(),
        })
        .expect("PCM");
        decoder
            .decode(&frames[0].data)
            .expect("decodes")
            .samples()
            .to_vec()
    }

    #[test]
    fn round_trips_on_each_grid() {
        let s16 = [-1.0, 0.5, 12_345.0 / 32_768.0];
        assert_eq!(round_trip(PcmEncoding::S16Le, &s16), s16);
        assert_eq!(round_trip(PcmEncoding::S16Be, &s16), s16);
        assert_eq!(round_trip(PcmEncoding::S24Le, &s16), s16);
        assert_eq!(round_trip(PcmEncoding::S32Be, &s16), s16);
        assert_eq!(round_trip(PcmEncoding::F64Le, &[0.1]), [0.1]);
    }

    #[test]
    fn clips_and_rounds_like_ffmpeg() {
        assert_eq!(
            round_trip(PcmEncoding::S16Le, &[1.5, -2.0]),
            [32_767.0 / 32_768.0, -1.0]
        );
        // Half a step rounds to the even step.
        assert_eq!(
            round_trip(PcmEncoding::S16Le, &[0.5 / 32_768.0, 1.5 / 32_768.0]),
            [0.0, 2.0 / 32_768.0]
        );
        assert_eq!(
            round_trip(PcmEncoding::U8, &[1.0, -1.0]),
            [127.0 / 128.0, -1.0]
        );
    }

    #[test]
    fn counts_time_and_refuses_other_shapes() {
        let spec = AudioSpec::new(8000, 2);
        let mut encoder = PcmEncoder::try_new(&EncoderConfig {
            codec: AudioCodec::Pcm(PcmEncoding::S16Le),
            spec,
            bit_rate: None,
            bits_per_sample: None,
        })
        .expect("PCM");
        let first = encoder
            .encode(&PcmBuffer::from_interleaved(spec, vec![0.0; 8]))
            .expect("first");
        let second = encoder
            .encode(&PcmBuffer::from_interleaved(spec, vec![0.0; 2]))
            .expect("second");
        assert_eq!((first[0].pts, first[0].duration), (0, 4));
        assert_eq!((second[0].pts, second[0].duration), (4, 1));
        let mono = PcmBuffer::from_interleaved(AudioSpec::new(8000, 1), vec![0.0]);
        assert!(encoder.encode(&mono).is_err(), "mono into a stereo encoder");
    }
}
