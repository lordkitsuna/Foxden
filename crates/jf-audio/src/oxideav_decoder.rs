//! `OxideavDecoder`: the oxideav codecs (AC-3 and E-AC-3 from
//! `oxideav-ac3`) behind our `AudioDecoder`. Asked for 32-bit float with
//! no downmix, the AC-3 decoder hands out interleaved samples in WAVE
//! channel order (ffmpeg's) with full dynamic range control, as ffmpeg's
//! `ac3`/`eac3` decoders do by default.

use oxideav_core::CodecId;
use oxideav_core::CodecParameters;
use oxideav_core::Decoder;
use oxideav_core::Error as OxideavError;
use oxideav_core::Frame;
use oxideav_core::Packet;
use oxideav_core::SampleFormat;
use oxideav_core::TimeBase;

use crate::audio_codec::AudioCodec;
use crate::audio_decoder::AudioDecoder;
use crate::audio_decoder::DecoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// An oxideav decoder for one stream.
pub struct OxideavDecoder {
    codec: AudioCodec,
    inner: Box<dyn Decoder>,
    sample_rate: u32,
}

impl std::fmt::Debug for OxideavDecoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OxideavDecoder")
            .field("codec", &self.codec)
            .finish_non_exhaustive()
    }
}

impl OxideavDecoder {
    /// Whether an oxideav codec decodes `codec` here.
    #[must_use]
    pub fn handles(codec: AudioCodec) -> bool {
        matches!(codec, AudioCodec::Ac3 | AudioCodec::Eac3)
    }

    /// A decoder for `config`.
    ///
    /// # Errors
    ///
    /// `AudioError::Unsupported` for codecs oxideav does not decode here,
    /// `AudioError::Config` when it refuses the stream.
    pub fn try_new(config: &DecoderConfig) -> Result<Self, AudioError> {
        let codec = config.codec;
        if !Self::handles(codec) {
            return Err(AudioError::Unsupported { codec });
        }
        let mut parameters = CodecParameters::audio(CodecId::new(codec.ffmpeg_name()));
        parameters.sample_format = Some(SampleFormat::F32);
        parameters.sample_rate = Some(config.spec.sample_rate);
        let made = if codec == AudioCodec::Eac3 {
            oxideav_ac3::decoder::make_eac3_decoder(&parameters)
        } else {
            oxideav_ac3::decoder::make_decoder(&parameters)
        };
        let inner = made.map_err(|error| AudioError::Config {
            codec,
            reason: error.to_string(),
        })?;
        Ok(Self {
            codec,
            inner,
            sample_rate: config.spec.sample_rate,
        })
    }

    fn error(&self, error: &OxideavError) -> AudioError {
        AudioError::InvalidData {
            codec: self.codec,
            reason: error.to_string(),
        }
    }
}

impl AudioDecoder for OxideavDecoder {
    fn codec(&self) -> AudioCodec {
        self.codec
    }

    fn decode(&mut self, packet: &[u8]) -> Result<PcmBuffer, AudioError> {
        let rate = i64::from(self.sample_rate.max(1));
        let packet = Packet::new(0, TimeBase::new(1, rate), packet.to_vec());
        self.inner
            .send_packet(&packet)
            .map_err(|error| self.error(&error))?;
        let mut samples = Vec::new();
        let mut channels = 0;
        loop {
            match self.inner.receive_frame() {
                Ok(Frame::Audio(frame)) => {
                    let Some(bytes) = frame.data.first() else {
                        continue;
                    };
                    let frames = usize::try_from(frame.samples).unwrap_or(0).max(1);
                    channels = bytes.len() / 4 / frames;
                    let (words, _) = bytes.as_chunks::<4>();
                    for word in words {
                        samples.push(f32::from_le_bytes(*word));
                    }
                }
                Ok(_) => {}
                Err(OxideavError::NeedMore | OxideavError::Eof) => break,
                Err(error) => return Err(self.error(&error)),
            }
        }
        let channels = u16::try_from(channels).unwrap_or(0);
        let spec = AudioSpec::new(self.sample_rate, channels);
        if channels == 0 {
            return Ok(PcmBuffer::new(AudioSpec::new(self.sample_rate, 1)));
        }
        Ok(PcmBuffer::from_interleaved(spec, samples))
    }
}
