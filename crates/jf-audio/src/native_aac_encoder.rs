//! `NativeAacEncoder`: AAC-LC through `oxideav-aac`'s `StreamEncoder`,
//! behind our `AudioEncoder`. It takes float samples in ffmpeg's channel
//! order and makes one raw access unit per 1024 frames, with an
//! AudioSpecificConfig as extradata, as MP4 and Matroska carry them. The
//! low-pass follows ffmpeg's `aac` encoder. The encoder works one hop
//! behind, so a flush unit follows the last samples and the first unit
//! is 1024 frames of priming.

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

/// An AAC-LC encoder for one stream.
pub struct NativeAacEncoder {
    spec: AudioSpec,
    inner: StreamEncoder,
    extradata: Vec<u8>,
    pending: Vec<f64>,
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
        if !matches!(config.spec.channels, 1..=6 | 8) {
            return Err(refused(format!("{} channels", config.spec.channels)));
        }
        let channels =
            u8::try_from(config.spec.channels).map_err(|error| refused(error.to_string()))?;
        let bit_rate = config
            .bit_rate
            .unwrap_or(64_000 * u32::from(config.spec.channels));
        let mut inner =
            StreamEncoder::new(AacConfig::new(config.spec.sample_rate, channels, bit_rate))
                .map_err(|error| refused(error.to_string()))?;
        inner.set_raw(true);
        inner.set_bandwidth(Some(f64::from(cutoff(
            bit_rate,
            config.spec.channels,
            config.spec.sample_rate,
        ))));
        let extradata = inner
            .audio_specific_config()
            .map_err(|error| refused(error.to_string()))?;
        let priming = i64::try_from(inner.priming_samples()).unwrap_or(0);
        Ok(Self {
            spec: config.spec,
            inner,
            extradata,
            pending: Vec::new(),
            next_pts: -priming,
        })
    }

    /// The next packet, from one access unit.
    fn packet(&mut self, data: Vec<u8>) -> EncodedFrame {
        let duration = u32::try_from(FRAME).unwrap_or(u32::MAX);
        let packet = EncodedFrame {
            data,
            pts: self.next_pts,
            duration,
        };
        self.next_pts += i64::from(duration);
        packet
    }

    fn encoded(&mut self, samples: &[f64]) -> Result<EncodedFrame, AudioError> {
        let unit = self
            .inner
            .encode_access_unit_f64(samples)
            .map_err(library_error)?;
        Ok(self.packet(unit))
    }
}

/// An `oxideav-aac` failure as ours.
fn library_error(error: oxideav_aac::Error) -> AudioError {
    AudioError::InvalidData {
        codec: AudioCodec::Aac,
        reason: error.to_string(),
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
        u32::try_from(self.inner.priming_samples()).unwrap_or(0)
    }

    fn encode(&mut self, pcm: &PcmBuffer) -> Result<Vec<EncodedFrame>, AudioError> {
        if pcm.spec() != self.spec {
            return Err(AudioError::ShapeMismatch {
                reference: self.spec,
                candidate: pcm.spec(),
            });
        }
        for sample in pcm.samples() {
            self.pending.push(f64::from(*sample));
        }
        let hop = FRAME * usize::from(self.spec.channels);
        let mut packets = Vec::new();
        while self.pending.len() >= hop {
            let samples: Vec<f64> = self.pending.drain(..hop).collect();
            packets.push(self.encoded(&samples)?);
        }
        Ok(packets)
    }

    /// The last partial hop (padded with silence by the encoder), then the
    /// flush unit.
    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        let mut packets = Vec::new();
        if !self.pending.is_empty() {
            let samples = std::mem::take(&mut self.pending);
            packets.push(self.encoded(&samples)?);
        }
        let flush = self.inner.finish_access_unit().map_err(library_error)?;
        packets.push(self.packet(flush));
        Ok(packets)
    }
}

/// ffmpeg's `AAC_CUTOFF_FROM_BITRATE`: the low-pass its `aac` encoder
/// applies, in Hz.
fn cutoff(bit_rate: u32, channels: u16, sample_rate: u32) -> u32 {
    let per_channel = bit_rate / u32::from(channels.max(1));
    (per_channel / 5)
        .max((per_channel * 15 / 32).saturating_sub(5500))
        .min(3000 + per_channel / 4)
        .min(12_000 + per_channel / 16)
        .min(22_000)
        .min(sample_rate / 2)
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
            "raw units, not ADTS frames"
        );
    }

    #[test]
    fn cuts_off_where_ffmpeg_does() {
        assert_eq!(cutoff(96_000, 2, 48_000), 15_000);
        assert_eq!(cutoff(128_000, 2, 48_000), 16_000);
        assert_eq!(cutoff(64_000, 1, 22_050), 11_025);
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
