//! The audio encoders playback decisions assume until the backend chain
//! (Phase 12) reports what is installed: those of Jellyfin's required
//! list that jellyfin-ffmpeg 7.1 builds in (`EncoderValidator`).

use crate::stream_builder::TranscoderSupport;

/// jellyfin-ffmpeg's audio encoders on Jellyfin's required list.
const AUDIO_ENCODERS: [&str; 9] = [
    "aac",
    "ac3",
    "alac",
    "dca",
    "libmp3lame",
    "libopus",
    "libvorbis",
    "flac",
    "truehd",
];

/// `MediaEncoder.CanEncodeToAudioCodec` with jellyfin-ffmpeg's encoders.
#[derive(Debug, Clone, Copy, Default)]
pub struct AssumedEncoders;

impl TranscoderSupport for AssumedEncoders {
    /// Opus and MP3 by their library encoders; other names as they are
    /// (so `eac3` and `vorbis` are not available, as in Jellyfin).
    fn can_encode_to_audio_codec(&self, codec: &str) -> bool {
        let encoder = if codec.eq_ignore_ascii_case("opus") {
            "libopus"
        } else if codec.eq_ignore_ascii_case("mp3") {
            "libmp3lame"
        } else {
            codec
        };
        AUDIO_ENCODERS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(encoder))
    }
}

#[cfg(test)]
mod tests {
    use super::AssumedEncoders;
    use crate::stream_builder::TranscoderSupport;

    #[test]
    fn encoders() {
        for codec in ["AAC", "mp3", "opus", "flac", "dca", "libvorbis"] {
            assert!(AssumedEncoders.can_encode_to_audio_codec(codec), "{codec}");
        }
        for codec in ["eac3", "vorbis", "dts", ""] {
            assert!(!AssumedEncoders.can_encode_to_audio_codec(codec), "{codec}");
        }
    }
}
