//! `NativeOpusDecoder`: Opus through the pure-Rust `opus-pure` crate (a
//! port of libopus 1.6.1), behind our `AudioDecoder`. The stream's setup is an `OpusHead`
//! (Matroska `CodecPrivate`) or MP4's `dOps` box; output is 48 kHz with the
//! header's gain applied and channels in ffmpeg's order, as jellyfin-ffmpeg
//! decodes it. Pre-skip is not trimmed here (the transcode path does it).

use opus_pure::ChannelLayout;
use opus_pure::OpusMSDecoder;

use crate::audio_codec::AudioCodec;
use crate::audio_decoder::AudioDecoder;
use crate::audio_decoder::DecoderConfig;
use crate::audio_error::AudioError;
use crate::audio_spec::AudioSpec;
use crate::channel_order;
use crate::pcm_buffer::PcmBuffer;

/// Opus always decodes at 48 kHz here, as ffmpeg's decoder does.
const RATE: i32 = 48_000;

/// The most frames one Opus packet holds (120 ms).
const MAX_FRAMES: usize = 5760;

/// The parts of an Opus header the decoder needs.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OpusHeader {
    channels: u8,
    /// Q7.8 dB.
    gain: i16,
    family: u8,
    streams: u8,
    coupled: u8,
    mapping: Vec<u8>,
}

/// An Opus decoder for one stream.
pub struct NativeOpusDecoder {
    inner: OpusMSDecoder,
    header: OpusHeader,
    scratch: Vec<f32>,
}

impl std::fmt::Debug for NativeOpusDecoder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("NativeOpusDecoder")
            .field("header", &self.header)
            .finish_non_exhaustive()
    }
}

impl NativeOpusDecoder {
    /// A decoder for `config`.
    ///
    /// # Errors
    ///
    /// `AudioError::Unsupported` for layouts other than the standard ones
    /// of mapping families 0 and 1, `AudioError::Config` for a missing or
    /// bad header.
    pub fn try_new(config: &DecoderConfig) -> Result<Self, AudioError> {
        let codec = AudioCodec::Opus;
        let header = read_header(&config.extradata).ok_or_else(|| AudioError::Config {
            codec,
            reason: "no usable OpusHead or dOps".to_owned(),
        })?;
        // opus-pure decodes the standard layouts of families 0 and 1; a
        // stream with its own table, or ambisonics, stays on ffmpeg.
        let standard = ChannelLayout::surround(usize::from(header.channels), header.family).ok();
        let fits = standard.is_some_and(|layout| {
            layout.nb_streams == usize::from(header.streams)
                && layout.nb_coupled_streams == usize::from(header.coupled)
                && layout.mapping == header.mapping
        });
        if !fits {
            return Err(AudioError::Unsupported { codec });
        }
        let inner = OpusMSDecoder::new(RATE, usize::from(header.channels), header.family).map_err(
            |error| AudioError::Config {
                codec,
                reason: error.to_string(),
            },
        )?;
        Ok(Self {
            inner,
            scratch: vec![0.0; MAX_FRAMES * usize::from(header.channels)],
            header,
        })
    }
}

impl AudioDecoder for NativeOpusDecoder {
    fn codec(&self) -> AudioCodec {
        AudioCodec::Opus
    }

    fn decode(&mut self, packet: &[u8]) -> Result<PcmBuffer, AudioError> {
        let frames = self
            .inner
            .decode(packet, MAX_FRAMES, &mut self.scratch)
            .map_err(|error| AudioError::InvalidData {
                codec: AudioCodec::Opus,
                reason: error.to_string(),
            })?;
        let channels = usize::from(self.header.channels);
        let mut samples = self.scratch[..frames * channels].to_vec();
        if self.header.gain != 0 {
            let factor = 10_f32.powf(f32::from(self.header.gain) / (20.0 * 256.0));
            for sample in &mut samples {
                *sample *= factor;
            }
        }
        if self.header.family == 1
            && let Some(offsets) = channel_order::vorbis_offsets(channels)
        {
            channel_order::reorder(&mut samples, offsets);
        }
        let spec = AudioSpec::new(RATE.unsigned_abs(), u16::from(self.header.channels));
        Ok(PcmBuffer::from_interleaved(spec, samples))
    }
}

/// The header from Matroska's `OpusHead` or the `dOps` box in an MP4
/// sample entry.
fn read_header(extradata: &[u8]) -> Option<OpusHeader> {
    if let Some(head) = extradata.strip_prefix(b"OpusHead") {
        // Version, channels, pre-skip (LE), input rate (LE), gain (LE), family.
        let [
            _,
            channels,
            _,
            _,
            _,
            _,
            _,
            _,
            gain_low,
            gain_high,
            family,
            rest @ ..,
        ] = head
        else {
            return None;
        };
        return header(
            *channels,
            i16::from_le_bytes([*gain_low, *gain_high]),
            *family,
            rest,
        );
    }
    let at = extradata.windows(4).position(|window| window == b"dOps")?;
    // Version, channels, pre-skip (BE), input rate (BE), gain (BE), family.
    let [
        _,
        channels,
        _,
        _,
        _,
        _,
        _,
        _,
        gain_high,
        gain_low,
        family,
        rest @ ..,
    ] = &extradata[at + 4..]
    else {
        return None;
    };
    header(
        *channels,
        i16::from_be_bytes([*gain_high, *gain_low]),
        *family,
        rest,
    )
}

/// The header for `channels`, with the stream layout family 0 implies or
/// the table that follows for other families.
fn header(channels: u8, gain: i16, family: u8, table: &[u8]) -> Option<OpusHeader> {
    if channels == 0 {
        return None;
    }
    let (streams, coupled, mapping) = if family == 0 {
        if channels > 2 {
            return None;
        }
        (1, channels - 1, (0..channels).collect())
    } else {
        let [streams, coupled, mapping @ ..] = table else {
            return None;
        };
        let mapping = mapping.get(..usize::from(channels))?.to_vec();
        (*streams, *coupled, mapping)
    };
    Some(OpusHeader {
        channels,
        gain,
        family,
        streams,
        coupled,
        mapping,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_opus_head_and_dops() {
        let mut head = b"OpusHead\x01\x06\x38\x01\x80\xbb\x00\x00\x00\x01\x01".to_vec();
        head.extend_from_slice(&[4, 2, 0, 4, 1, 2, 3, 5]);
        let header = read_header(&head).expect("OpusHead");
        assert_eq!(
            (
                header.channels,
                header.family,
                header.streams,
                header.coupled
            ),
            (6, 1, 4, 2)
        );
        assert_eq!(header.mapping, [0, 4, 1, 2, 3, 5]);
        assert_eq!(header.gain, 256);

        let dops = b"\x00\x00\x00\x13dOps\x00\x02\x01\x38\x00\x00\xbb\x80\x00\x00\x00";
        let header = read_header(dops).expect("dOps");
        assert_eq!((header.channels, header.streams, header.coupled), (2, 1, 1));
        assert_eq!(header.mapping, [0, 1]);
    }

    #[test]
    fn refuses_bad_headers() {
        assert_eq!(read_header(b"OpusHead\x01"), None);
        assert_eq!(
            read_header(b"OpusHead\x01\x03\x00\x00\x00\x00\x00\x00\x00\x00\x00"),
            None,
            "3 channels, family 0"
        );
        assert_eq!(read_header(b""), None);
    }
}
