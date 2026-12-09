//! `NativeAacEncoder`: AAC-LC through `oxideav-aac`'s `StreamEncoder`,
//! behind our `AudioEncoder`. It takes 16-bit samples (quantised as ffmpeg
//! converts float to `s16`) in ffmpeg's channel order and makes one ADTS
//! frame per 1024 frames; the ADTS header is cut off, so packets are raw
//! AAC with an AudioSpecificConfig as extradata, as MP4 and Matroska carry
//! them. The encoder works one hop behind, so a flush frame follows the
//! last samples and the first frame is 1024 frames of priming.

use oxideav_aac::encoder::EncoderConfig as AacConfig;
use oxideav_aac::encoder::StreamEncoder;

use crate::audio_codec::AudioCodec;
use crate::audio_encoder::AudioEncoder;
use crate::audio_encoder::EncodedFrame;
use crate::audio_encoder::EncoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// Frames per AAC frame.
const FRAME: usize = 1024;

/// The sample rates an AudioSpecificConfig indexes (Table 1.18), up to
/// index 11, the last the encoder's tables cover.
const RATES: [u32; 12] = [
    96_000, 88_200, 64_000, 48_000, 44_100, 32_000, 24_000, 22_050, 16_000, 12_000, 11_025, 8_000,
];

/// An AAC-LC encoder for one stream.
pub struct NativeAacEncoder {
    spec: AudioSpec,
    inner: StreamEncoder,
    extradata: Vec<u8>,
    pending: Vec<i16>,
    next_pts: i64,
}

impl std::fmt::Debug for NativeAacEncoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeAacEncoder")
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

impl NativeAacEncoder {
    /// An encoder for `config` (128 kbit/s per stereo pair when it names
    /// no bit rate).
    ///
    /// # Errors
    ///
    /// `AudioError::Unsupported` for other codecs, `AudioError::Config` for
    /// rates and channel counts an AudioSpecificConfig cannot name.
    pub fn try_new(config: &EncoderConfig) -> Result<Self, AudioError> {
        let codec = AudioCodec::Aac;
        if config.codec != codec {
            return Err(AudioError::Unsupported {
                codec: config.codec,
            });
        }
        let refused = |reason: String| AudioError::Config { codec, reason };
        let rate_index = RATES
            .iter()
            .position(|rate| *rate == config.spec.sample_rate)
            .ok_or_else(|| refused(format!("{} Hz", config.spec.sample_rate)))?;
        let channel_configuration = match config.spec.channels {
            channels @ 1..=6 => channels,
            8 => 7,
            other => return Err(refused(format!("{other} channels"))),
        };
        let channels =
            u8::try_from(config.spec.channels).map_err(|error| refused(error.to_string()))?;
        let bit_rate = config
            .bit_rate
            .unwrap_or(64_000 * u32::from(config.spec.channels));
        let inner = StreamEncoder::new(AacConfig {
            sample_rate: config.spec.sample_rate,
            channels,
            bitrate: bit_rate,
        })
        .map_err(|error| refused(error.to_string()))?;
        // AudioSpecificConfig: object type 2 (LC), rate index, channels.
        let rate_index = u16::try_from(rate_index).unwrap_or(0);
        let config_word = (2 << 11) | (rate_index << 7) | (channel_configuration << 3);
        Ok(Self {
            spec: config.spec,
            inner,
            extradata: config_word.to_be_bytes().to_vec(),
            pending: Vec::new(),
            next_pts: -i64::try_from(FRAME).unwrap_or(0),
        })
    }

    /// A raw AAC packet from an ADTS frame the encoder made.
    fn packet(&mut self, adts: &[u8]) -> Result<EncodedFrame, AudioError> {
        // A 7-byte header, 9 with a CRC (protection_absent clear).
        let header = if adts.get(1).is_some_and(|byte| byte & 1 == 1) {
            7
        } else {
            9
        };
        let data = adts
            .get(header..)
            .ok_or_else(|| AudioError::InvalidData {
                codec: AudioCodec::Aac,
                reason: "short ADTS frame".to_owned(),
            })?
            .to_vec();
        let duration = u32::try_from(FRAME).unwrap_or(u32::MAX);
        let packet = EncodedFrame {
            data,
            pts: self.next_pts,
            duration,
        };
        self.next_pts += i64::from(duration);
        Ok(packet)
    }

    fn encoded(&mut self, samples: &[i16]) -> Result<EncodedFrame, AudioError> {
        let adts = self
            .inner
            .encode_frame(samples)
            .map_err(|error| AudioError::InvalidData {
                codec: AudioCodec::Aac,
                reason: error.to_string(),
            })?;
        self.packet(&adts)
    }
}

impl AudioEncoder for NativeAacEncoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Aac
    }

    fn extradata(&self) -> &[u8] {
        &self.extradata
    }

    fn delay(&self) -> u32 {
        u32::try_from(FRAME).unwrap_or(0)
    }

    fn encode(&mut self, pcm: &PcmBuffer) -> Result<Vec<EncodedFrame>, AudioError> {
        if pcm.spec() != self.spec {
            return Err(AudioError::ShapeMismatch {
                reference: self.spec,
                candidate: pcm.spec(),
            });
        }
        for sample in pcm.samples() {
            let value = (f64::from(*sample) * 32_768.0)
                .round_ties_even()
                .clamp(-32_768.0, 32_767.0);
            #[expect(clippy::cast_possible_truncation, reason = "clamped to the i16 range")]
            self.pending.push(value as i16);
        }
        let hop = FRAME * usize::from(self.spec.channels);
        let mut packets = Vec::new();
        while self.pending.len() >= hop {
            let samples: Vec<i16> = self.pending.drain(..hop).collect();
            packets.push(self.encoded(&samples)?);
        }
        Ok(packets)
    }

    /// The last partial hop (padded with silence by the encoder), then the
    /// flush frame.
    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        let mut packets = Vec::new();
        if !self.pending.is_empty() {
            let samples = std::mem::take(&mut self.pending);
            packets.push(self.encoded(&samples)?);
        }
        let flush = self
            .inner
            .finish()
            .map_err(|error| AudioError::InvalidData {
                codec: AudioCodec::Aac,
                reason: error.to_string(),
            })?;
        packets.push(self.packet(&flush)?);
        Ok(packets)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config(rate: u32, channels: u16) -> EncoderConfig {
        EncoderConfig {
            codec: AudioCodec::Aac,
            spec: AudioSpec::new(rate, channels),
            bit_rate: Some(128_000),
            bits_per_sample: None,
        }
    }

    #[test]
    fn writes_the_config_and_raw_frames() {
        let mut encoder = NativeAacEncoder::try_new(&config(48_000, 2)).expect("AAC");
        // LC, 48 kHz (index 3), stereo.
        assert_eq!(encoder.extradata(), &[0x11, 0x90]);
        let signal = crate::test_signal::test_signal(AudioSpec::new(48_000, 2), 2500);
        let mut packets = encoder.encode(&signal).expect("encodes");
        packets.extend(encoder.finish().expect("finishes"));
        assert_eq!(packets.len(), 4, "two hops, the rest, the flush");
        assert_eq!(packets[0].pts, -1024);
        assert!(
            packets
                .iter()
                .all(|packet| packet.data.first() != Some(&0xFF)),
            "no ADTS sync words left"
        );
    }

    #[test]
    fn refuses_what_a_config_cannot_name() {
        assert!(
            NativeAacEncoder::try_new(&config(44_000, 2)).is_err(),
            "44 kHz"
        );
        assert!(
            NativeAacEncoder::try_new(&config(48_000, 7)).is_err(),
            "7 channels"
        );
    }
}
