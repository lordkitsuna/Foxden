//! `AudioCodec`: the audio codecs the harness and the native path know,
//! named as ffprobe names them (foxden-probe's `codec_name`).

use std::fmt;

/// How plain PCM samples are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PcmEncoding {
    U8,
    S16Le,
    S16Be,
    S24Le,
    S24Be,
    S32Le,
    S32Be,
    F32Le,
    F32Be,
    F64Le,
    F64Be,
}

impl PcmEncoding {
    /// The bits one sample of one channel takes.
    #[must_use]
    pub fn bits_per_sample(self) -> u32 {
        match self {
            Self::U8 => 8,
            Self::S16Le | Self::S16Be => 16,
            Self::S24Le | Self::S24Be => 24,
            Self::S32Le | Self::S32Be | Self::F32Le | Self::F32Be => 32,
            Self::F64Le | Self::F64Be => 64,
        }
    }

    /// ffmpeg's name for it (`pcm_s16le`).
    #[must_use]
    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::U8 => "pcm_u8",
            Self::S16Le => "pcm_s16le",
            Self::S16Be => "pcm_s16be",
            Self::S24Le => "pcm_s24le",
            Self::S24Be => "pcm_s24be",
            Self::S32Le => "pcm_s32le",
            Self::S32Be => "pcm_s32be",
            Self::F32Le => "pcm_f32le",
            Self::F32Be => "pcm_f32be",
            Self::F64Le => "pcm_f64le",
            Self::F64Be => "pcm_f64be",
        }
    }

    const ALL: [Self; 11] = [
        Self::U8,
        Self::S16Le,
        Self::S16Be,
        Self::S24Le,
        Self::S24Be,
        Self::S32Le,
        Self::S32Be,
        Self::F32Le,
        Self::F32Be,
        Self::F64Le,
        Self::F64Be,
    ];
}

/// An audio codec.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AudioCodec {
    Pcm(PcmEncoding),
    Mp2,
    Mp3,
    Aac,
    Ac3,
    Eac3,
    Dts,
    TrueHd,
    Mlp,
    Flac,
    Alac,
    Vorbis,
    Opus,
}

impl AudioCodec {
    /// The codec ffprobe calls `name`, if it is one of ours.
    #[must_use]
    pub fn from_ffmpeg_name(name: &str) -> Option<Self> {
        let codec = match name {
            "mp2" => Self::Mp2,
            "mp3" => Self::Mp3,
            "aac" => Self::Aac,
            "ac3" => Self::Ac3,
            "eac3" => Self::Eac3,
            "dts" => Self::Dts,
            "truehd" => Self::TrueHd,
            "mlp" => Self::Mlp,
            "flac" => Self::Flac,
            "alac" => Self::Alac,
            "vorbis" => Self::Vorbis,
            "opus" => Self::Opus,
            _ => {
                let encoding = PcmEncoding::ALL
                    .into_iter()
                    .find(|encoding| encoding.ffmpeg_name() == name)?;
                Self::Pcm(encoding)
            }
        };
        Some(codec)
    }

    /// ffmpeg's name for it.
    #[must_use]
    pub fn ffmpeg_name(self) -> &'static str {
        match self {
            Self::Pcm(encoding) => encoding.ffmpeg_name(),
            Self::Mp2 => "mp2",
            Self::Mp3 => "mp3",
            Self::Aac => "aac",
            Self::Ac3 => "ac3",
            Self::Eac3 => "eac3",
            Self::Dts => "dts",
            Self::TrueHd => "truehd",
            Self::Mlp => "mlp",
            Self::Flac => "flac",
            Self::Alac => "alac",
            Self::Vorbis => "vorbis",
            Self::Opus => "opus",
        }
    }

    /// The name the status file and the enabled list use: `pcm` for
    /// every PCM encoding (one decoder and one encoder serve them all),
    /// ffmpeg's name otherwise.
    #[must_use]
    pub fn family(self) -> &'static str {
        match self {
            Self::Pcm(_) => "pcm",
            other => other.ffmpeg_name(),
        }
    }

    /// A decoder of a lossless codec must give back the samples exactly
    /// (ADR 0040).
    #[must_use]
    pub fn is_lossless(self) -> bool {
        matches!(
            self,
            Self::Pcm(_) | Self::TrueHd | Self::Mlp | Self::Flac | Self::Alac
        )
    }
}

impl fmt::Display for AudioCodec {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.ffmpeg_name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_round_trip() {
        let codecs = [
            AudioCodec::Mp2,
            AudioCodec::Mp3,
            AudioCodec::Aac,
            AudioCodec::Ac3,
            AudioCodec::Eac3,
            AudioCodec::Dts,
            AudioCodec::TrueHd,
            AudioCodec::Mlp,
            AudioCodec::Flac,
            AudioCodec::Alac,
            AudioCodec::Vorbis,
            AudioCodec::Opus,
        ];
        let pcm = PcmEncoding::ALL.into_iter().map(AudioCodec::Pcm);
        for codec in codecs.into_iter().chain(pcm) {
            assert_eq!(
                AudioCodec::from_ffmpeg_name(codec.ffmpeg_name()),
                Some(codec),
                "{codec}"
            );
        }
        assert_eq!(AudioCodec::from_ffmpeg_name("pcm_bluray"), None);
        assert_eq!(AudioCodec::from_ffmpeg_name("wmav2"), None);
    }

    #[test]
    fn lossless_codecs() {
        assert!(AudioCodec::Flac.is_lossless(), "FLAC");
        assert!(AudioCodec::Pcm(PcmEncoding::S24Le).is_lossless(), "PCM");
        assert!(!AudioCodec::Opus.is_lossless(), "Opus");
        assert_eq!(PcmEncoding::S24Be.bits_per_sample(), 24);
    }
}
