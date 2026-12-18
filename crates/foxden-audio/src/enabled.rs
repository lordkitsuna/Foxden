//! Which native codecs the backend chain may use (ADR 0040): only those
//! whose harness cases pass in `docs/codec-status.md`, which a test here
//! checks.

use crate::audio_codec::AudioCodec;

/// Decoding or encoding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodecDirection {
    Decode,
    Encode,
}

/// Every codec family, in the status file's order.
pub const FAMILIES: [&str; 13] = [
    "pcm", "mp2", "mp3", "aac", "ac3", "eac3", "dts", "truehd", "mlp", "flac", "alac", "vorbis",
    "opus",
];

/// The enabled families by direction. Add one only with its harness
/// cases passing, and with real recordings decoding as ffmpeg decodes
/// them: the harness's synthetic clips missed the faults below
/// (docs/pitfalls.md), whose streams ffmpeg decodes instead. Off
/// although their cases pass:
/// - AC3 decoding: oxideav-ac3's bit allocation reads some broadcast
///   frames out of step, the rest of the frame loud noise;
/// - DTS decoding: oxideav-dts decodes real tracks about 30 dB too loud.
const ENABLED: [(CodecDirection, &str); 12] = [
    (CodecDirection::Decode, "pcm"),
    (CodecDirection::Encode, "pcm"),
    (CodecDirection::Decode, "mp2"),
    (CodecDirection::Decode, "mp3"),
    (CodecDirection::Decode, "flac"),
    (CodecDirection::Decode, "alac"),
    (CodecDirection::Decode, "aac"),
    (CodecDirection::Decode, "opus"),
    (CodecDirection::Decode, "eac3"),
    (CodecDirection::Encode, "flac"),
    (CodecDirection::Encode, "opus"),
    (CodecDirection::Encode, "aac"),
];

/// Whether the native `direction` of `codec` may be used.
#[must_use]
pub fn is_enabled(direction: CodecDirection, codec: AudioCodec) -> bool {
    is_family_enabled(direction, codec.family())
}

/// Whether the native `direction` of the codec family `family` may be
/// used.
#[must_use]
pub fn is_family_enabled(direction: CodecDirection, family: &str) -> bool {
    ENABLED.contains(&(direction, family))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_codec::PcmEncoding;

    /// The summary rows of the status file: family, decoder, encoder.
    fn summary() -> Vec<(String, String, String)> {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/codec-status.md");
        let text = std::fs::read_to_string(path).expect("docs/codec-status.md");
        let mut rows = Vec::new();
        for line in text.lines().skip_while(|line| *line != "## Summary") {
            let cells: Vec<&str> = line.split('|').map(str::trim).collect();
            if let [_, family, decoder, encoder, _] = cells.as_slice()
                && FAMILIES.contains(family)
            {
                rows.push((
                    (*family).to_owned(),
                    (*decoder).to_owned(),
                    (*encoder).to_owned(),
                ));
            }
            if line.starts_with("## ") && line != "## Summary" {
                break;
            }
        }
        rows
    }

    #[test]
    fn enabled_codecs_pass_in_the_status_file() {
        let rows = summary();
        assert_eq!(
            rows.len(),
            FAMILIES.len(),
            "a summary row per family: {rows:?}"
        );
        for (family, decoder, encoder) in rows {
            for (direction, status) in [
                (CodecDirection::Decode, decoder),
                (CodecDirection::Encode, encoder),
            ] {
                let enabled = is_family_enabled(direction, &family);
                assert_eq!(
                    status == "enabled",
                    enabled,
                    "{family} {direction:?}: the status file says {status:?}; run `cargo xtask codec-status`"
                );
            }
        }
    }

    #[test]
    fn families_cover_every_codec() {
        assert!(
            is_enabled(CodecDirection::Decode, AudioCodec::Pcm(PcmEncoding::S16Be)),
            "PCM"
        );
        assert!(is_enabled(CodecDirection::Encode, AudioCodec::Aac), "AAC");
        assert!(
            !is_enabled(CodecDirection::Encode, AudioCodec::Mp3),
            "no MP3 encoder yet"
        );
        for codec in [
            AudioCodec::Mp2,
            AudioCodec::TrueHd,
            AudioCodec::Pcm(PcmEncoding::U8),
        ] {
            assert!(FAMILIES.contains(&codec.family()), "{codec}");
        }
    }
}
