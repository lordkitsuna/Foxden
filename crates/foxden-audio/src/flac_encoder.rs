//! `FlacEncoder`: FLAC through `flacenc`, behind our `AudioEncoder`.
//! Samples are quantised as ffmpeg converts float to `s16`/`s32`, cut into
//! fixed blocks of 4096 frames and encoded one frame at a time; the
//! STREAMINFO (the extradata) is kept up to date with each frame, so it is
//! complete after `finish`. Its MD5 stays zero ("not computed").

use flacenc::bitsink::ByteSink;
use flacenc::component::StreamInfo;
use flacenc::config;
use flacenc::error::Verified;
use flacenc::source::FrameBuf;

use crate::audio_codec::AudioCodec;
use crate::audio_encoder::AudioEncoder;
use crate::audio_encoder::EncodedFrame;
use crate::audio_encoder::EncoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// Frames per FLAC frame (ffmpeg's default for 44.1 and 48 kHz too).
const BLOCK_SIZE: usize = 4096;

/// A FLAC encoder for one stream.
pub struct FlacEncoder {
    spec: AudioSpec,
    bits: u32,
    config: Verified<config::Encoder>,
    stream_info: StreamInfo,
    extradata: Vec<u8>,
    /// Interleaved samples not yet in a frame.
    pending: Vec<i32>,
    frame_number: usize,
    next_pts: i64,
}

impl std::fmt::Debug for FlacEncoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("FlacEncoder")
            .field("spec", &self.spec)
            .field("bits", &self.bits)
            .finish_non_exhaustive()
    }
}

impl FlacEncoder {
    /// An encoder for `config`: 16 bits per sample unless it asks for 24.
    ///
    /// # Errors
    ///
    /// `AudioError::Unsupported` for other codecs, `AudioError::Config` for
    /// other depths or shapes FLAC cannot hold.
    pub fn try_new(config: &EncoderConfig) -> Result<Self, AudioError> {
        let codec = AudioCodec::Flac;
        if config.codec != codec {
            return Err(AudioError::Unsupported {
                codec: config.codec,
            });
        }
        let bits = config.bits_per_sample.unwrap_or(16);
        let refused = |reason: String| AudioError::Config { codec, reason };
        if bits != 16 && bits != 24 {
            return Err(refused(format!("{bits}-bit FLAC")));
        }
        let channels = usize::from(config.spec.channels);
        let rate = usize::try_from(config.spec.sample_rate).unwrap_or(0);
        let stream_info = StreamInfo::new(rate, channels, usize::try_from(bits).unwrap_or(16))
            .map_err(|error| refused(error.to_string()))?;
        let mut encoder_config = config::Encoder::default();
        encoder_config.block_size = BLOCK_SIZE;
        encoder_config.multithread = false;
        let verified = flacenc::error::Verify::into_verified(encoder_config)
            .map_err(|(_, error)| refused(error.to_string()))?;
        let mut encoder = Self {
            spec: config.spec,
            bits,
            config: verified,
            stream_info,
            extradata: Vec::new(),
            pending: Vec::new(),
            frame_number: 0,
            next_pts: 0,
        };
        encoder.extradata = encoder.stream_info_bytes()?;
        Ok(encoder)
    }

    fn error(reason: impl std::fmt::Display) -> AudioError {
        AudioError::Config {
            codec: AudioCodec::Flac,
            reason: reason.to_string(),
        }
    }

    fn stream_info_bytes(&self) -> Result<Vec<u8>, AudioError> {
        use flacenc::component::BitRepr;
        let mut sink = ByteSink::new();
        self.stream_info.write(&mut sink).map_err(Self::error)?;
        Ok(sink.into_inner())
    }

    /// One FLAC frame from the first `frames` pending frames.
    fn frame(&mut self, frames: usize) -> Result<EncodedFrame, AudioError> {
        use flacenc::component::BitRepr;
        use flacenc::source::Fill;
        let channels = usize::from(self.spec.channels);
        let mut buffer = FrameBuf::with_size(channels, frames).map_err(Self::error)?;
        let taken: Vec<i32> = self.pending.drain(..frames * channels).collect();
        buffer.fill_interleaved(&taken).map_err(Self::error)?;
        let frame = flacenc::encode_fixed_size_frame(
            &self.config,
            &buffer,
            self.frame_number,
            &self.stream_info,
        )
        .map_err(Self::error)?;
        self.stream_info.update_frame_info(&frame);
        self.extradata = self.stream_info_bytes()?;
        let mut sink = ByteSink::new();
        frame.write(&mut sink).map_err(Self::error)?;
        self.frame_number += 1;
        let duration = u32::try_from(frames).unwrap_or(u32::MAX);
        let encoded = EncodedFrame {
            data: sink.into_inner(),
            pts: self.next_pts,
            duration,
        };
        self.next_pts += i64::from(duration);
        Ok(encoded)
    }
}

impl AudioEncoder for FlacEncoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Flac
    }

    fn extradata(&self) -> &[u8] {
        &self.extradata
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
        let scale = f64::from(1_u32 << (self.bits - 1));
        for sample in pcm.samples() {
            let value = (f64::from(*sample) * scale)
                .round_ties_even()
                .clamp(-scale, scale - 1.0);
            #[expect(
                clippy::cast_possible_truncation,
                reason = "clamped to the sample range"
            )]
            self.pending.push(value as i32);
        }
        let channels = usize::from(self.spec.channels);
        let mut frames = Vec::new();
        while self.pending.len() >= BLOCK_SIZE * channels {
            frames.push(self.frame(BLOCK_SIZE)?);
        }
        Ok(frames)
    }

    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        let left = self.pending.len() / usize::from(self.spec.channels.max(1));
        if left == 0 {
            return Ok(Vec::new());
        }
        Ok(vec![self.frame(left)?])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_decoder::AudioDecoder;
    use crate::audio_decoder::DecoderConfig;
    use crate::symphonia_decoder::SymphoniaDecoder;

    fn config(bits: Option<u32>) -> EncoderConfig {
        EncoderConfig {
            codec: AudioCodec::Flac,
            spec: AudioSpec::new(48_000, 2),
            bit_rate: None,
            bits_per_sample: bits,
        }
    }

    #[test]
    fn round_trips_through_the_native_decoder() {
        let mut encoder = FlacEncoder::try_new(&config(Some(24))).expect("FLAC");
        let signal = crate::test_signal::test_signal(AudioSpec::new(48_000, 2), 10_000);
        let mut frames = encoder.encode(&signal).expect("encodes");
        frames.extend(encoder.finish().expect("finishes"));
        assert_eq!(frames.len(), 3, "two full blocks and the rest");
        assert_eq!(frames[2].pts, 8192);
        assert_eq!(encoder.extradata().len(), 34, "STREAMINFO");
        let mut decoder = SymphoniaDecoder::try_new(&DecoderConfig {
            codec: AudioCodec::Flac,
            spec: signal.spec(),
            extradata: encoder.extradata().to_vec(),
        })
        .expect("decoder");
        let mut decoded = PcmBuffer::new(signal.spec());
        for frame in &frames {
            decoded.append(&decoder.decode(&frame.data).expect("decodes"));
        }
        assert_eq!(decoded, signal);
    }

    #[test]
    fn refuses_other_depths() {
        assert!(FlacEncoder::try_new(&config(Some(20))).is_err(), "20-bit");
        assert!(
            FlacEncoder::try_new(&config(None)).is_ok(),
            "16-bit default"
        );
    }
}
