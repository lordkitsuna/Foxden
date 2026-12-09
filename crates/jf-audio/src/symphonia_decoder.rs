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
    /// Whether symphonia decodes `codec` here.
    #[must_use]
    pub fn handles(codec: AudioCodec) -> bool {
        codec_id(codec).is_some()
    }

    /// A decoder for `config`.
    ///
    /// # Errors
    ///
    /// `AudioError::Unsupported` for codecs symphonia does not decode
    /// here, `AudioError::Config` when symphonia refuses the setup.
    pub fn try_new(config: &DecoderConfig) -> Result<Self, AudioError> {
        let codec = config.codec;
        let id = codec_id(codec).ok_or(AudioError::Unsupported { codec })?;
        if codec == AudioCodec::Aac && !is_plain_aac(&config.extradata) {
            return Err(AudioError::Unsupported { codec });
        }
        let mut parameters = AudioCodecParameters::new();
        parameters
            .for_codec(id)
            .with_sample_rate(config.spec.sample_rate);
        if let Some(positions) = Position::from_count(u32::from(config.spec.channels)) {
            parameters.with_channels(Channels::Positioned(positions));
        }
        let extradata = symphonia_extradata(codec, &config.extradata);
        if !extradata.is_empty() {
            parameters.with_extra_data(extradata.to_vec().into_boxed_slice());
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
        if self.codec == AudioCodec::Vorbis
            && let Some(offsets) = vorbis_offsets(usize::from(channels))
        {
            reorder(&mut self.samples, offsets);
        }
        Ok(PcmBuffer::from_interleaved(spec, self.samples.clone()))
    }
}

/// symphonia's id for the codecs we let it decode.
fn codec_id(codec: AudioCodec) -> Option<AudioCodecId> {
    match codec {
        AudioCodec::Mp2 => Some(well_known::CODEC_ID_MP2),
        AudioCodec::Mp3 => Some(well_known::CODEC_ID_MP3),
        AudioCodec::Flac => Some(well_known::CODEC_ID_FLAC),
        AudioCodec::Alac => Some(well_known::CODEC_ID_ALAC),
        AudioCodec::Vorbis => Some(well_known::CODEC_ID_VORBIS),
        AudioCodec::Aac => Some(well_known::CODEC_ID_AAC),
        _ => None,
    }
}

/// The setup bytes as symphonia reads them. Matroska stores FLAC's `fLaC`
/// marker and metadata blocks, MP4 the whole sample entry with a `dfLa`
/// or `alac` box inside; symphonia wants FLAC's bare STREAMINFO and ALAC's
/// 24- or 48-byte magic cookie.
fn symphonia_extradata(codec: AudioCodec, extradata: &[u8]) -> &[u8] {
    match codec {
        AudioCodec::Flac => {
            let blocks = match extradata {
                [b'f', b'L', b'a', b'C', rest @ ..] => rest,
                other => box_body(other, b"dfLa")
                    .and_then(|body| body.get(4..))
                    .unwrap_or(other),
            };
            // A STREAMINFO block header: type 0 (the last-block flag aside), 34 bytes.
            match blocks {
                [kind, 0, 0, 34, info @ ..] if kind & 0x7F == 0 && info.len() >= 34 => &info[..34],
                other => other,
            }
        }
        AudioCodec::Alac if extradata.len() != 24 && extradata.len() != 48 => {
            box_body(extradata, b"alac")
                .and_then(|body| body.get(4..))
                .filter(|cookie| cookie.len() == 24 || cookie.len() == 48)
                .unwrap_or(extradata)
        }
        _ => extradata,
    }
}

/// The body of the last box of type `kind` in `bytes` whose size fits,
/// found by its type and the size before it (MP4 sample entries nest
/// their configuration boxes after fields of fixed size).
fn box_body<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    let mut found = None;
    for at in 4..bytes.len().saturating_sub(3) {
        if &bytes[at..at + 4] != kind {
            continue;
        }
        let size = u32::from_be_bytes([bytes[at - 4], bytes[at - 3], bytes[at - 2], bytes[at - 1]]);
        let end = (at - 4).checked_add(usize::try_from(size).ok()?)?;
        if size >= 8 && end <= bytes.len() {
            found = Some(&bytes[at + 4..end]);
        }
    }
    found
}

/// Whether symphonia decodes the AAC stream an AudioSpecificConfig
/// describes: AAC-LC (object type 2) in mono or stereo. It refuses more
/// channels ("too complex") and has no SBR or PS (HE-AAC), so those stay
/// on ffmpeg.
fn is_plain_aac(config: &[u8]) -> bool {
    let [first, second, ..] = config else {
        return false;
    };
    let object_type = first >> 3;
    let frequency_index = ((first & 0x07) << 1) | (second >> 7);
    let channel_configuration = (second >> 3) & 0x0F;
    object_type == 2 && frequency_index != 15 && matches!(channel_configuration, 1 | 2)
}

/// Vorbis channels in the order jellyfin-ffmpeg puts them, from the
/// Vorbis order symphonia decodes them in (ffmpeg's
/// `ff_vorbis_channel_layout_offsets`): output channel `i` is input
/// channel `offsets[i]`.
fn vorbis_offsets(channels: usize) -> Option<&'static [usize]> {
    const OFFSETS: [&[usize]; 6] = [
        &[0, 2, 1],
        &[0, 1, 2, 3],
        &[0, 2, 1, 3, 4],
        &[0, 2, 1, 5, 3, 4],
        &[0, 2, 1, 6, 5, 3, 4],
        &[0, 2, 1, 7, 5, 6, 3, 4],
    ];
    OFFSETS.get(channels.checked_sub(3)?).copied()
}

/// Reorders interleaved `samples` of `offsets.len()` channels.
fn reorder(samples: &mut [f32], offsets: &[usize]) {
    let mut frame = vec![0.0; offsets.len()];
    for chunk in samples.chunks_exact_mut(offsets.len()) {
        frame.copy_from_slice(chunk);
        for (output, input) in chunk.iter_mut().zip(offsets) {
            *output = frame[*input];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flac_extradata_is_the_bare_stream_info() {
        let info: Vec<u8> = (0..34).collect();
        let mut matroska = b"fLaC\x80\x00\x00\x22".to_vec();
        matroska.extend_from_slice(&info);
        matroska.extend_from_slice(&[0x84, 0, 0, 1, 9]);
        assert_eq!(
            symphonia_extradata(AudioCodec::Flac, &matroska),
            info.as_slice()
        );
        let mut mp4 = vec![0, 0, 0, 50, b'f', b'L', b'a', b'C', 0, 0, 0, 0];
        mp4.extend_from_slice(&[
            0, 0, 0, 50, b'd', b'f', b'L', b'a', 0, 0, 0, 0, 0x80, 0, 0, 34,
        ]);
        mp4.extend_from_slice(&info);
        assert_eq!(
            symphonia_extradata(AudioCodec::Flac, &mp4[..]),
            info.as_slice()
        );
        assert_eq!(
            symphonia_extradata(AudioCodec::Flac, &info),
            info.as_slice()
        );
        assert_eq!(
            symphonia_extradata(AudioCodec::Vorbis, &matroska),
            matroska.as_slice()
        );
    }

    #[test]
    fn alac_cookie_from_an_mp4_sample_entry() {
        let cookie: Vec<u8> = (100..124).collect();
        let mut entry = vec![0, 0, 0, 72, b'a', b'l', b'a', b'c', 0, 0, 0, 0, 0, 0, 0, 1];
        entry.extend_from_slice(&[0; 20]);
        entry.extend_from_slice(&[0, 0, 0, 36, b'a', b'l', b'a', b'c', 0, 0, 0, 0]);
        entry.extend_from_slice(&cookie);
        assert_eq!(
            symphonia_extradata(AudioCodec::Alac, &entry),
            cookie.as_slice()
        );
        assert_eq!(
            symphonia_extradata(AudioCodec::Alac, &cookie),
            cookie.as_slice()
        );
    }

    #[test]
    fn plain_aac_only() {
        // AAC-LC 48 kHz stereo, AAC-LC 48 kHz 5.1, HE-AAC (type 5) stereo.
        assert!(is_plain_aac(&[0x11, 0x90]), "LC stereo");
        assert!(!is_plain_aac(&[0x11, 0xB0]), "LC 5.1");
        assert!(!is_plain_aac(&[0x2B, 0x92, 0x08, 0x00]), "HE-AAC");
        assert!(!is_plain_aac(&[]), "no config");
    }

    #[test]
    fn vorbis_51_in_ffmpegs_order() {
        // Vorbis order: FL, FC, FR, RL, RR, LFE.
        let mut samples = vec![1.0, 2.0, 3.0, 4.0, 5.0, 6.0];
        reorder(&mut samples, vorbis_offsets(6).expect("5.1"));
        // ffmpeg's: FL, FR, FC, LFE, BL, BR.
        assert_eq!(samples, [1.0, 3.0, 2.0, 6.0, 4.0, 5.0]);
        assert_eq!(vorbis_offsets(2), None);
    }
}
