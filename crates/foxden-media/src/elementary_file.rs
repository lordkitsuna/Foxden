//! `ElementaryFile`: an encoder's packets as a file jellyfin-ffmpeg reads,
//! for the encoder harness (ADR 0040): WAV for little-endian PCM, ADTS for
//! AAC, a native FLAC stream, and the codecs that frame themselves (AC-3,
//! E-AC-3, MP3, MP2, DTS, TrueHD, MLP) back to back, and Ogg for Opus.

use foxden_audio::AudioCodec;
use foxden_audio::AudioSpec;
use foxden_audio::EncodedFrame;
use foxden_audio::PcmEncoding;
use foxden_audio::WavSamples;

use crate::adts::Adts;

/// A file's bytes and the ffmpeg format (`-f`) that reads them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementaryFile {
    pub bytes: Vec<u8>,
    pub format: &'static str,
}

impl ElementaryFile {
    /// `frames` of `codec` with its `extradata`, in `spec`'s shape.
    ///
    /// # Errors
    ///
    /// When no file is written for the codec (yet), or the setup is not
    /// usable (an AAC config ADTS cannot carry).
    pub fn from_frames(
        codec: AudioCodec,
        spec: AudioSpec,
        extradata: &[u8],
        frames: &[EncodedFrame],
    ) -> Result<Self, String> {
        let joined = || {
            let mut bytes = Vec::new();
            for frame in frames {
                bytes.extend_from_slice(&frame.data);
            }
            bytes
        };
        let file = |format, bytes| Ok(Self { bytes, format });
        match codec {
            AudioCodec::Pcm(encoding) => {
                let samples =
                    wav_samples(encoding).ok_or_else(|| format!("WAV cannot hold {codec}"))?;
                file("wav", foxden_audio::write_wav(spec, samples, &joined()))
            }
            AudioCodec::Aac => {
                let adts =
                    Adts::from_config(extradata).ok_or("ADTS cannot carry this AAC config")?;
                let mut bytes = Vec::new();
                for frame in frames {
                    bytes.extend_from_slice(&adts.header(frame.data.len()));
                    bytes.extend_from_slice(&frame.data);
                }
                file("aac", bytes)
            }
            AudioCodec::Flac => file("flac", flac_stream(extradata, &joined())?),
            AudioCodec::Ac3 => file("ac3", joined()),
            AudioCodec::Eac3 => file("eac3", joined()),
            AudioCodec::Mp3 => file("mp3", joined()),
            AudioCodec::Mp2 => file("mp2", joined()),
            AudioCodec::Dts => file("dts", joined()),
            AudioCodec::TrueHd => file("truehd", joined()),
            AudioCodec::Mlp => file("mlp", joined()),
            AudioCodec::Opus => file(
                "ogg",
                foxden_audio::write_ogg_opus(extradata, frames)
                    .map_err(|error| error.to_string())?,
            ),
            AudioCodec::Alac | AudioCodec::Vorbis => {
                Err(format!("no file is written for {codec} yet"))
            }
        }
    }
}

/// How WAV stores `encoding`, if it can.
fn wav_samples(encoding: PcmEncoding) -> Option<WavSamples> {
    match encoding {
        PcmEncoding::U8 => Some(WavSamples::Integer { bits: 8 }),
        PcmEncoding::S16Le => Some(WavSamples::Integer { bits: 16 }),
        PcmEncoding::S24Le => Some(WavSamples::Integer { bits: 24 }),
        PcmEncoding::S32Le => Some(WavSamples::Integer { bits: 32 }),
        PcmEncoding::F32Le => Some(WavSamples::Float),
        _ => None,
    }
}

/// A native FLAC stream: the marker, STREAMINFO (the encoder's extradata,
/// with or without the marker and block header) as the last metadata
/// block, then the frames.
fn flac_stream(extradata: &[u8], frames: &[u8]) -> Result<Vec<u8>, String> {
    let stream_info = match extradata {
        [b'f', b'L', b'a', b'C', _, _, _, _, rest @ ..] => rest,
        other => other,
    };
    if stream_info.len() != 34 {
        return Err(format!("STREAMINFO is {} bytes, not 34", stream_info.len()));
    }
    let mut bytes = b"fLaC\x80\x00\x00\x22".to_vec();
    bytes.extend_from_slice(stream_info);
    bytes.extend_from_slice(frames);
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(data: &[u8]) -> EncodedFrame {
        EncodedFrame {
            data: data.to_vec(),
            pts: 0,
            duration: 1024,
        }
    }

    #[test]
    fn adts_frames_get_headers() {
        // AAC-LC, 48 kHz (index 3), stereo.
        let file = ElementaryFile::from_frames(
            AudioCodec::Aac,
            AudioSpec::new(48_000, 2),
            &[0x11, 0x90],
            &[frame(&[1, 2, 3]), frame(&[4])],
        )
        .expect("ADTS");
        assert_eq!(file.format, "aac");
        assert_eq!(file.bytes.len(), 7 + 3 + 7 + 1);
        assert_eq!(&file.bytes[..2], &[0xFF, 0xF1]);
        assert_eq!(&file.bytes[7..10], &[1, 2, 3]);
    }

    #[test]
    fn flac_gets_its_marker_once() {
        let info = [0_u8; 34];
        let bare = flac_stream(&info, &[9]).expect("bare STREAMINFO");
        let mut marked = b"fLaC\x80\x00\x00\x22".to_vec();
        marked.extend_from_slice(&info);
        assert_eq!(flac_stream(&marked, &[9]).expect("marked"), bare);
        assert_eq!(bare.len(), 4 + 4 + 34 + 1);
        assert!(flac_stream(&[0; 10], &[]).is_err(), "short STREAMINFO");
    }

    #[test]
    fn some_codecs_have_no_file_yet() {
        let spec = AudioSpec::new(48_000, 2);
        let vorbis = ElementaryFile::from_frames(AudioCodec::Vorbis, spec, &[], &[]);
        assert!(vorbis.is_err(), "no Vorbis file");
        let opus = ElementaryFile::from_frames(AudioCodec::Opus, spec, &[], &[]);
        assert!(opus.is_err(), "Opus needs its header");
        let big_endian =
            ElementaryFile::from_frames(AudioCodec::Pcm(PcmEncoding::S16Be), spec, &[], &[]);
        assert!(big_endian.is_err(), "WAV is little-endian");
    }
}
