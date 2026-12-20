//! File kinds by extension. Lists from Jellyfin's `NamingOptions.cs`
//! (video, audio, subtitle) and `BaseItem.SupportedImageExtensions`. The
//! audio list leaves out Jellyfin's playlist formats `pls` and `xsp`,
//! which made broken tracks in music libraries.
//!
//! Some extensions are both audio and video (`ogg`, `3gp`, `nsv`, `rm`,
//! `strm`); the library type decides.

use std::ffi::OsStr;
use std::path::Path;

const VIDEO: &[&str] = &[
    "001", "3g2", "3gp", "amv", "asf", "asx", "avi", "bin", "bivx", "divx", "dv", "dvr-ms", "f4v",
    "fli", "flv", "ifo", "img", "iso", "m2t", "m2ts", "m2v", "m4v", "mkv", "mk3d", "mov", "mp4",
    "mpe", "mpeg", "mpg", "mts", "mxf", "nrg", "nsv", "nuv", "ogg", "ogm", "ogv", "pva", "qt",
    "rec", "rm", "rmvb", "strm", "svq3", "tp", "ts", "ty", "viv", "vob", "vp3", "webm", "wmv",
    "wtv", "xvid",
];

const AUDIO: &[&str] = &[
    "669", "3gp", "aa", "aac", "aax", "ac3", "act", "adp", "adplug", "adx", "afc", "amf", "aif",
    "aiff", "alac", "amr", "ape", "ast", "au", "awb", "cda", "cue", "dmf", "dsf", "dsm", "dsp",
    "dts", "dvf", "eac3", "ec3", "far", "flac", "gdm", "gsm", "gym", "hps", "imf", "it", "m15",
    "m4a", "m4b", "mac", "med", "mka", "mmf", "mod", "mogg", "mp2", "mp3", "mpa", "mpc", "mpp",
    "mp+", "msv", "nmf", "nsf", "nsv", "oga", "ogg", "okt", "opus", "ra", "rf64", "rm", "s3m",
    "sfx", "shn", "sid", "stm", "strm", "ult", "uni", "vox", "wav", "wma", "wv", "xm", "ymf",
];

const SUBTITLE: &[&str] = &[
    "ass", "mks", "sami", "smi", "srt", "ssa", "sub", "sup", "vtt",
];

/// `NamingOptions.LyricFileExtensions`.
const LYRIC: &[&str] = &["lrc", "elrc", "txt"];

const IMAGE: &[&str] = &["png", "jpg", "jpeg", "webp", "tbn", "gif", "svg"];

/// The extension of `file_name` without the dot (`None` for `.hidden` or no
/// dot), as `Path::extension` defines it.
#[must_use]
pub fn extension(file_name: &str) -> Option<&str> {
    Path::new(file_name).extension().and_then(OsStr::to_str)
}

/// `file_name` without its extension (`Path::file_stem`).
#[must_use]
pub fn stem(file_name: &str) -> &str {
    Path::new(file_name)
        .file_stem()
        .and_then(OsStr::to_str)
        .unwrap_or(file_name)
}

fn has_extension_in(file_name: &str, list: &[&str]) -> bool {
    extension(file_name)
        .is_some_and(|found| list.iter().any(|known| known.eq_ignore_ascii_case(found)))
}

/// A video file.
#[must_use]
pub fn is_video(file_name: &str) -> bool {
    has_extension_in(file_name, VIDEO)
}

/// An audio file.
#[must_use]
pub fn is_audio(file_name: &str) -> bool {
    has_extension_in(file_name, AUDIO)
}

/// An external subtitle file.
#[must_use]
pub fn is_subtitle(file_name: &str) -> bool {
    has_extension_in(file_name, SUBTITLE)
}

/// An external lyrics file (`.txt` too, next to a track).
#[must_use]
pub fn is_lyric(file_name: &str) -> bool {
    has_extension_in(file_name, LYRIC)
}

/// An image the server can serve as artwork.
#[must_use]
pub fn is_image(file_name: &str) -> bool {
    has_extension_in(file_name, IMAGE)
}

/// A Kodi NFO file.
#[must_use]
pub fn is_nfo(file_name: &str) -> bool {
    extension(file_name).is_some_and(|found| found.eq_ignore_ascii_case("nfo"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_by_extension_ignore_case() {
        assert!(is_video("Ant-Man and the Wasp (2018).MKV"));
        assert!(is_video("x.dvr-ms"));
        assert!(is_audio("01 - Track.flac"));
        assert!(
            !is_audio("Road Trip.pls") && !is_audio("Recent.xsp"),
            "playlists"
        );
        assert!(is_subtitle("S01E01 Title.en.forced.srt"));
        assert!(is_image("poster.JPG"));
        assert!(is_nfo("tvshow.nfo"));
        assert!(!is_video("notes.txt"));
        assert!(!is_video("mkv"));
        assert!(!is_nfo(".nfo"));
    }

    #[test]
    fn ambiguous_extensions_are_both() {
        assert!(is_video("a.ogg") && is_audio("a.ogg"));
    }

    #[test]
    fn extension_and_stem_follow_path_rules() {
        assert_eq!(extension("S01E01 Title.en.srt"), Some("srt"));
        assert_eq!(stem("S01E01 Title.en.srt"), "S01E01 Title.en");
        assert_eq!(extension(".hidden"), None);
        assert_eq!(stem("noext"), "noext");
    }
}
