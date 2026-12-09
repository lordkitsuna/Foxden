//! `NativeOpusEncoder`: Opus through `opus-pure` (a libopus 1.6.1 port),
//! behind our `AudioEncoder`, set as ffmpeg's `libopus` encoder is by
//! default (20 ms packets, the `Audio` application, complexity 10,
//! unconstrained VBR);
//! mono and stereo only, as one stream (mapping family 0). opus-pure's
//! surround encoder splits the bit rate evenly and has no LFE mode, so
//! 5.1 fell 4 dB below libopus at 25 % over its rate: more channels are
//! declined and stay on ffmpeg. The extradata is
//! an `OpusHead`; `write_ogg_opus` puts packets into an Ogg file.

use opus_pure::Application;
use opus_pure::ChannelLayout;
use opus_pure::OggOpusWriter;
use opus_pure::OpusHead;
use opus_pure::OpusMSEncoder;
use opus_pure::RateControl;

use crate::audio_codec::AudioCodec;
use crate::audio_encoder::AudioEncoder;
use crate::audio_encoder::EncodedFrame;
use crate::audio_encoder::EncoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::pcm_buffer::PcmBuffer;

/// The largest packet one frame can make.
const MAX_PACKET: usize = 1275 * 3 * 8;

/// An Opus encoder for one stream.
pub struct NativeOpusEncoder {
    spec: AudioSpec,
    inner: OpusMSEncoder,
    head: OpusHead,
    extradata: Vec<u8>,
    frame_size: usize,
    pending: Vec<f32>,
    next_pts: i64,
}

impl std::fmt::Debug for NativeOpusEncoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeOpusEncoder")
            .field("spec", &self.spec)
            .finish_non_exhaustive()
    }
}

impl NativeOpusEncoder {
    /// An encoder for `config`.
    ///
    /// # Errors
    ///
    /// `AudioError::Unsupported` for other codecs and more than two
    /// channels, `AudioError::Config` for rates Opus does not take (8, 12,
    /// 16, 24 and 48 kHz).
    pub fn try_new(config: &EncoderConfig) -> Result<Self, AudioError> {
        let codec = AudioCodec::Opus;
        if config.codec != codec {
            return Err(AudioError::Unsupported {
                codec: config.codec,
            });
        }
        let refused = |reason: String| AudioError::Config { codec, reason };
        let channels = usize::from(config.spec.channels);
        if !(1..=2).contains(&channels) {
            return Err(AudioError::Unsupported { codec });
        }
        let rate =
            i32::try_from(config.spec.sample_rate).map_err(|error| refused(error.to_string()))?;
        let mut inner = OpusMSEncoder::new(rate, channels, 0, Application::Audio)
            .map_err(|error| refused(error.to_string()))?;
        if let Some(bit_rate) = config.bit_rate {
            inner.set_bitrate(i32::try_from(bit_rate).unwrap_or(i32::MAX));
        }
        // ffmpeg's libopus encoder: complexity 10, unconstrained VBR.
        for stream in inner.streams_mut() {
            stream.complexity = 10;
            stream.rate_control = RateControl::Vbr;
        }
        let head = OpusHead::for_ms_encoder(&inner, config.spec.sample_rate);
        Ok(Self {
            spec: config.spec,
            extradata: opus_head_bytes(&head),
            head,
            inner,
            frame_size: usize::try_from(config.spec.sample_rate / 50).unwrap_or(960),
            pending: Vec::new(),
            next_pts: 0,
        })
    }

    /// One packet from the first `frame_size` pending frames.
    fn packet(&mut self) -> Result<EncodedFrame, AudioError> {
        let channels = usize::from(self.spec.channels);
        let input: Vec<f32> = self.pending.drain(..self.frame_size * channels).collect();
        let mut output = vec![0_u8; MAX_PACKET];
        let size = self
            .inner
            .encode(&input, self.frame_size, &mut output)
            .map_err(|error| AudioError::InvalidData {
                codec: AudioCodec::Opus,
                reason: error.to_string(),
            })?;
        output.truncate(size);
        let duration = u32::try_from(self.frame_size).unwrap_or(u32::MAX);
        let packet = EncodedFrame {
            data: output,
            pts: self.next_pts - i64::from(self.delay()),
            duration,
        };
        self.next_pts += i64::from(duration);
        Ok(packet)
    }
}

impl AudioEncoder for NativeOpusEncoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Opus
    }

    fn extradata(&self) -> &[u8] {
        &self.extradata
    }

    fn delay(&self) -> u32 {
        u32::from(self.head.pre_skip)
    }

    fn encode(&mut self, pcm: &PcmBuffer) -> Result<Vec<EncodedFrame>, AudioError> {
        if pcm.spec() != self.spec {
            return Err(AudioError::ShapeMismatch {
                reference: self.spec,
                candidate: pcm.spec(),
            });
        }
        self.pending.extend_from_slice(pcm.samples());
        let mut packets = Vec::new();
        while self.pending.len() >= self.frame_size * usize::from(self.spec.channels) {
            packets.push(self.packet()?);
        }
        Ok(packets)
    }

    /// The rest, padded with silence to a whole packet.
    fn finish(&mut self) -> Result<Vec<EncodedFrame>, AudioError> {
        if self.pending.is_empty() {
            return Ok(Vec::new());
        }
        let whole = self.frame_size * usize::from(self.spec.channels);
        self.pending.resize(whole, 0.0);
        Ok(vec![self.packet()?])
    }
}

/// An `OpusHead` (RFC 7845 section 5.1) as bytes.
fn opus_head_bytes(head: &OpusHead) -> Vec<u8> {
    let mut bytes = b"OpusHead\x01".to_vec();
    bytes.push(head.channel_count);
    bytes.extend_from_slice(&head.pre_skip.to_le_bytes());
    bytes.extend_from_slice(&head.input_sample_rate.to_le_bytes());
    bytes.extend_from_slice(&head.output_gain_q8.to_le_bytes());
    bytes.push(head.mapping_family);
    if head.mapping_family != 0 {
        bytes.push(head.stream_count);
        bytes.push(head.coupled_count);
        bytes.extend_from_slice(&head.channel_mapping);
    }
    bytes
}

/// An Ogg Opus file of `packets` with the `OpusHead` in `extradata` (as
/// `NativeOpusEncoder` makes it).
///
/// # Errors
///
/// `AudioError::Config` when `extradata` is not such a header or the
/// writer refuses a packet.
pub fn write_ogg_opus(extradata: &[u8], packets: &[EncodedFrame]) -> Result<Vec<u8>, AudioError> {
    let refused = |reason: String| AudioError::Config {
        codec: AudioCodec::Opus,
        reason,
    };
    let fields = extradata
        .strip_prefix(b"OpusHead")
        .filter(|fields| fields.len() >= 11)
        .ok_or_else(|| refused("no OpusHead".to_owned()))?;
    // The standard layout for the channels and family (the only ones the
    // encoder makes), then the header's own pre-skip and gain.
    let layout = ChannelLayout::surround(usize::from(fields[1]), fields[10])
        .map_err(|error| refused(error.to_string()))?;
    let rate = u32::from_le_bytes([fields[4], fields[5], fields[6], fields[7]]);
    let mut head = OpusHead::for_layout(&layout, rate);
    head.pre_skip = u16::from_le_bytes([fields[2], fields[3]]);
    head.output_gain_q8 = i16::from_le_bytes([fields[8], fields[9]]);
    let mut writer =
        OggOpusWriter::new(Vec::new(), head).map_err(|error| refused(error.to_string()))?;
    for packet in packets {
        writer
            .write_packet(&packet.data)
            .map_err(|error| refused(error.to_string()))?;
    }
    writer.finish().map_err(|error| refused(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_a_stereo_head_and_whole_packets() {
        let spec = AudioSpec::new(48_000, 2);
        let mut encoder = NativeOpusEncoder::try_new(&EncoderConfig {
            codec: AudioCodec::Opus,
            spec,
            bit_rate: Some(128_000),
            bits_per_sample: None,
        })
        .expect("Opus");
        let head = encoder.extradata().to_vec();
        assert!(head.starts_with(b"OpusHead\x01\x02"), "{head:?}");
        assert_eq!(head.len(), 19, "mapping family 0: no table");
        let signal = crate::test_signal::test_signal(spec, 2400);
        let mut packets = encoder.encode(&signal).expect("encodes");
        packets.extend(encoder.finish().expect("finishes"));
        assert_eq!(packets.len(), 3, "two 20 ms packets and a padded one");
        assert_eq!(packets[0].pts, -i64::from(encoder.delay()));
        let file = write_ogg_opus(&head, &packets).expect("Ogg");
        assert!(file.starts_with(b"OggS"), "an Ogg page");
    }

    #[test]
    fn refuses_rates_opus_lacks() {
        let config = EncoderConfig {
            codec: AudioCodec::Opus,
            spec: AudioSpec::new(44_100, 2),
            bit_rate: None,
            bits_per_sample: None,
        };
        assert!(NativeOpusEncoder::try_new(&config).is_err(), "44.1 kHz");
        let surround = EncoderConfig {
            spec: AudioSpec::new(48_000, 6),
            ..config
        };
        assert!(
            matches!(
                NativeOpusEncoder::try_new(&surround),
                Err(AudioError::Unsupported { .. })
            ),
            "5.1 stays on ffmpeg"
        );
    }
}
