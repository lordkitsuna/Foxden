//! `OxideavDecoder`: the oxideav codecs behind our `AudioDecoder`.
//! `oxideav-ac3` (AC-3, E-AC-3), asked for 32-bit float with no downmix,
//! hands out interleaved samples in WAVE channel order (ffmpeg's) with
//! full dynamic range control, as ffmpeg's decoders do by default.
//! `oxideav-dts` decodes a DTS core to planar 32-bit integers in the
//! core's channel order (centre first, LFE last), which this wrapper
//! scales and reorders as ffmpeg's `dca` decoder lays them out.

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
use crate::channel_order;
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
        matches!(codec, AudioCodec::Ac3 | AudioCodec::Eac3 | AudioCodec::Dts)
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
        let made = match codec {
            AudioCodec::Eac3 => oxideav_ac3::decoder::make_eac3_decoder(&parameters),
            AudioCodec::Dts => oxideav_dts::make_decoder(&parameters),
            _ => oxideav_ac3::decoder::make_decoder(&parameters),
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
                    let added = if self.codec == AudioCodec::Dts {
                        dts_samples(&frame.data, packet.data.as_slice(), &mut samples)
                    } else {
                        interleaved_samples(&frame.data, frame.samples, &mut samples)
                    };
                    channels = added.unwrap_or(channels);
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

/// Appends one interleaved little-endian `f32` plane (`oxideav-ac3`);
/// the channel count, or `None` for an empty frame.
fn interleaved_samples(planes: &[Vec<u8>], frames: u32, samples: &mut Vec<f32>) -> Option<usize> {
    let bytes = planes.first()?;
    let frames = usize::try_from(frames).ok()?.max(1);
    let (words, _) = bytes.as_chunks::<4>();
    for word in words {
        samples.push(f32::from_le_bytes(*word));
    }
    Some(bytes.len() / 4 / frames)
}

/// Full scale of `oxideav-dts`'s integer samples (32-bit).
const DTS_SCALE: f32 = 1.0 / 2_147_483_648.0;

/// Appends planar little-endian `i32` planes (`oxideav-dts`) interleaved,
/// scaled and in ffmpeg's channel order (from the frame header's AMODE in
/// `packet`); the channel count, or `None` for an empty frame.
fn dts_samples(planes: &[Vec<u8>], packet: &[u8], samples: &mut Vec<f32>) -> Option<usize> {
    let first = planes.first()?;
    let frames = first.len() / 4;
    let amode = oxideav_dts::parse_frame_header(packet).ok()?.amode;
    let positions = channel_order::dts_offsets(amode, false)?.len();
    let offsets = channel_order::dts_offsets(amode, planes.len() > positions)?;
    if offsets.len() != planes.len() {
        return None;
    }
    for frame in 0..frames {
        for input in &offsets {
            let bytes = &planes[*input][frame * 4..frame * 4 + 4];
            let value = i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            #[expect(
                clippy::cast_precision_loss,
                reason = "rounded as ffmpeg's s32 to float conversion"
            )]
            samples.push(value as f32 * DTS_SCALE);
        }
    }
    Some(planes.len())
}
