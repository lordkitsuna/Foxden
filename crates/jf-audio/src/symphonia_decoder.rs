//! `SymphoniaDecoder`: the codecs symphonia decodes, behind our
//! `AudioDecoder` (PLAN section 3.2). Packets come one at a time from our
//! demuxers, so symphonia's own formats are not used; it gets the
//! stream's rate, channels and setup bytes, and does no gapless trimming
//! (jellyfin-ffmpeg's decode, the harness's reference, does none from
//! Matroska either).

use symphonia::core::audio::Channels;
use symphonia::core::audio::Position;
use symphonia::core::codecs::audio::AudioCodecId;
use symphonia::core::codecs::audio::AudioCodecParameters;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::audio::well_known;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::packet::PacketRef;
use symphonia::core::units::Duration;
use symphonia::core::units::Timestamp;

use crate::audio_codec::AudioCodec;
use crate::audio_decoder::AudioDecoder;
use crate::audio_decoder::DecoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// A symphonia decoder for one stream.
pub struct SymphoniaDecoder {
    codec: AudioCodec,
    inner: Box<dyn symphonia::core::codecs::audio::AudioDecoder>,
    samples: Vec<f32>,
}

impl std::fmt::Debug for SymphoniaDecoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SymphoniaDecoder")
            .field("codec", &self.codec)
            .finish_non_exhaustive()
    }
}

impl SymphoniaDecoder {
    /// A decoder for `config`.
    ///
    /// # Errors
    ///
    /// `AudioError::Unsupported` for codecs symphonia does not decode
    /// here, `AudioError::Config` when symphonia refuses the setup.
    pub fn try_new(config: &DecoderConfig) -> Result<Self, AudioError> {
        let codec = config.codec;
        let id = codec_id(codec).ok_or(AudioError::Unsupported { codec })?;
        let mut parameters = AudioCodecParameters::new();
        parameters
            .for_codec(id)
            .with_sample_rate(config.spec.sample_rate);
        if let Some(positions) = Position::from_count(u32::from(config.spec.channels)) {
            parameters.with_channels(Channels::Positioned(positions));
        }
        if !config.extradata.is_empty() {
            parameters.with_extra_data(config.extradata.clone().into_boxed_slice());
        }
        let options = AudioDecoderOptions::default().gapless(false);
        let inner = symphonia::default::get_codecs()
            .make_audio_decoder(&parameters, &options)
            .map_err(|error| AudioError::Config {
                codec,
                reason: error.to_string(),
            })?;
        Ok(Self {
            codec,
            inner,
            samples: Vec::new(),
        })
    }
}

impl AudioDecoder for SymphoniaDecoder {
    fn codec(&self) -> AudioCodec {
        self.codec
    }

    fn decode(&mut self, packet: &[u8]) -> Result<PcmBuffer, AudioError> {
        let packet = PacketRef::new(0, Timestamp::ZERO, Duration::ZERO, packet);
        let decoded = self
            .inner
            .decode_ref(&packet)
            .map_err(|error| match error {
                SymphoniaError::Unsupported(feature) => AudioError::Config {
                    codec: self.codec,
                    reason: format!("unsupported: {feature}"),
                },
                other => AudioError::InvalidData {
                    codec: self.codec,
                    reason: other.to_string(),
                },
            })?;
        let channels = u16::try_from(decoded.spec().channels().count()).unwrap_or(0);
        let spec = AudioSpec::new(decoded.spec().rate(), channels);
        if decoded.frames() == 0 || channels == 0 {
            return Ok(PcmBuffer::new(spec));
        }
        decoded.copy_to_vec_interleaved::<f32>(&mut self.samples);
        Ok(PcmBuffer::from_interleaved(spec, self.samples.clone()))
    }
}

/// symphonia's id for the codecs we let it decode.
fn codec_id(codec: AudioCodec) -> Option<AudioCodecId> {
    match codec {
        AudioCodec::Mp2 => Some(well_known::CODEC_ID_MP2),
        AudioCodec::Mp3 => Some(well_known::CODEC_ID_MP3),
        _ => None,
    }
}
