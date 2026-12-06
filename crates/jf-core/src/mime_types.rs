//! `MediaBrowser.Model.Net.MimeTypes`: MIME types by file extension, with
//! Jellyfin's overrides over the MimeTypes package's table and its
//! `video/<extension>` catch-all for video files.

use std::borrow::Cow;

use crate::mime_types_table::MIME_TYPES;

/// Extensions Jellyfin always treats as video files.
const VIDEO_EXTENSIONS: [&str; 30] = [
    "3gp", "asf", "avi", "divx", "dvr-ms", "f4v", "flv", "img", "iso", "m2t", "m2ts", "m2v", "m4v",
    "mk3d", "mkv", "mov", "mp4", "mpg", "mpeg", "mts", "ogg", "ogm", "ogv", "rec", "ts", "rmvb",
    "vob", "webm", "wmv", "wtv",
];

/// Jellyfin's own types, ahead of the package's.
const OVERRIDES: [(&str, &str); 25] = [
    ("azw3", "application/vnd.amazon.ebook"),
    ("cb7", "application/x-cb7"),
    ("cba", "application/x-cba"),
    ("cbr", "application/vnd.comicbook-rar"),
    ("cbt", "application/x-cbt"),
    ("cbz", "application/vnd.comicbook+zip"),
    ("tbn", "image/jpeg"),
    ("ass", "text/x-ssa"),
    ("ssa", "text/x-ssa"),
    ("edl", "text/plain"),
    ("html", "text/html; charset=UTF-8"),
    ("htm", "text/html; charset=UTF-8"),
    ("mpegts", "video/mp2t"),
    ("aac", "audio/aac"),
    ("ac3", "audio/ac3"),
    ("ape", "audio/x-ape"),
    ("dsf", "audio/dsf"),
    ("dsp", "audio/dsp"),
    ("flac", "audio/flac"),
    ("m4b", "audio/mp4"),
    ("mp3", "audio/mpeg"),
    ("vorbis", "audio/vorbis"),
    ("webma", "audio/webm"),
    ("wv", "audio/x-wavpack"),
    ("xsp", "audio/xsp"),
];

/// Jellyfin's extensions for MIME types, ahead of the package's.
const EXTENSIONS: [(&str, &str); 30] = [
    ("application/vnd.comicbook-rar", ".cbr"),
    ("application/vnd.comicbook+zip", ".cbz"),
    ("application/x-cb7", ".cb7"),
    ("application/x-cba", ".cba"),
    ("application/x-cbr", ".cbr"),
    ("application/x-cbt", ".cbt"),
    ("application/x-cbz", ".cbz"),
    ("application/x-javascript", ".js"),
    ("application/xml", ".xml"),
    ("application/x-mpegURL", ".m3u8"),
    ("audio/aac", ".aac"),
    ("audio/ac3", ".ac3"),
    ("audio/dsf", ".dsf"),
    ("audio/dsp", ".dsp"),
    ("audio/flac", ".flac"),
    ("audio/m4b", ".m4b"),
    ("audio/vorbis", ".vorbis"),
    ("audio/x-ape", ".ape"),
    ("audio/xsp", ".xsp"),
    ("audio/x-aac", ".aac"),
    ("audio/x-wavpack", ".wv"),
    ("image/jpeg", ".jpg"),
    ("image/tiff", ".tiff"),
    ("image/x-png", ".png"),
    ("image/x-icon", ".ico"),
    ("text/plain", ".txt"),
    ("text/rtf", ".rtf"),
    ("text/x-ssa", ".ssa"),
    ("video/vnd.mpeg.dash.mpd", ".mpd"),
    ("video/x-matroska", ".mkv"),
];

/// `MimeTypes.GetMimeType(fileName, null)`: the type for a file name or
/// path by its extension, `None` when unknown.
#[must_use]
pub fn mime_type(file_name: &str) -> Option<Cow<'static, str>> {
    let extension = extension(file_name);
    if let Some((_, mime_type)) = OVERRIDES
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(extension))
    {
        return Some(Cow::Borrowed(mime_type));
    }
    if let Some(mime_type) = package_type(extension) {
        return Some(Cow::Borrowed(mime_type));
    }
    if VIDEO_EXTENSIONS
        .iter()
        .any(|known| known.eq_ignore_ascii_case(extension))
    {
        return Some(Cow::Owned(format!(
            "video/{}",
            extension.to_ascii_lowercase()
        )));
    }
    None
}

/// `MimeTypes.GetMimeType(path)`: the type, `application/octet-stream`
/// when unknown.
#[must_use]
pub fn mime_type_or_octet_stream(file_name: &str) -> Cow<'static, str> {
    mime_type(file_name).unwrap_or(Cow::Borrowed("application/octet-stream"))
}

/// `MimeTypes.ToExtension`: the extension (with its dot) for a MIME type,
/// parameters ignored.
#[must_use]
pub fn to_extension(mime_type: &str) -> Option<String> {
    let essence = mime_type.split(';').next().unwrap_or_default();
    if let Some((_, extension)) = EXTENSIONS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(essence))
    {
        return Some((*extension).to_owned());
    }
    MIME_TYPES
        .iter()
        .find(|(_, known)| known.eq_ignore_ascii_case(essence))
        .map(|(extension, _)| format!(".{extension}"))
}

/// `MimeTypes.IsImage`.
#[must_use]
pub fn is_image(mime_type: &str) -> bool {
    mime_type
        .get(..6)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("image/"))
}

/// Everything after the last dot, as the package takes it. .NET's
/// `Path.GetExtension`, which Jellyfin's own tables use, stops at the last
/// path segment; no table key contains a `/`, so both find the same.
fn extension(path: &str) -> &str {
    path.rsplit_once('.').map_or("", |(_, after)| after)
}

/// The package's table (lowercase extensions, sorted).
fn package_type(extension: &str) -> Option<&'static str> {
    let lower = extension.to_ascii_lowercase();
    MIME_TYPES
        .binary_search_by(|(known, _)| (*known).cmp(lower.as_str()))
        .ok()
        .map(|index| MIME_TYPES[index].1)
}

#[cfg(test)]
mod tests {
    use super::is_image;
    use super::mime_type;
    use super::mime_type_or_octet_stream;
    use super::to_extension;

    #[test]
    fn media_files() {
        for (name, expected) in [
            ("/movies/Heat.mkv", "video/x-matroska"),
            ("HEAT.MKV", "video/x-matroska"),
            ("a.mp4", "video/mp4"),
            ("a.ts", "video/mp2t"),
            ("a.mpegts", "video/mp2t"),
            ("a.m2ts", "video/m2ts"),
            ("a.wtv", "video/wtv"),
            ("a.mts", "model/vnd.mts"),
            ("a.iso", "application/octet-stream"),
            ("a.mp3", "audio/mpeg"),
            ("a.m4a", "audio/mp4"),
            ("a.flac", "audio/flac"),
            ("a.opus", "audio/ogg"),
            ("a.ogg", "audio/ogg"),
            ("a.webma", "audio/webm"),
            ("a.ass", "text/x-ssa"),
            ("a.srt", "application/x-subrip"),
            ("a.vtt", "text/vtt"),
            ("a.html", "text/html; charset=UTF-8"),
            ("cover.tbn", "image/jpeg"),
            ("a.webp", "image/webp"),
        ] {
            assert_eq!(mime_type(name).as_deref(), Some(expected), "{name}");
        }
    }

    #[test]
    fn unknown_names() {
        for name in ["", "README", "a.", "a.xyz123"] {
            assert_eq!(mime_type(name), None, "{name}");
        }
        assert_eq!(
            mime_type_or_octet_stream("a.xyz123"),
            "application/octet-stream"
        );
        // The package looks past directory separators; Jellyfin's own
        // tables do not.
        assert_eq!(mime_type("/a.png/x").as_deref(), None);
        assert_eq!(mime_type("/x.y/mkv").as_deref(), None);
    }

    #[test]
    fn extensions() {
        for (mime, expected) in [
            ("video/x-matroska", Some(".mkv")),
            ("VIDEO/X-MATROSKA", Some(".mkv")),
            ("text/html; charset=UTF-8", Some(".htm")),
            ("image/png", Some(".png")),
            ("video/mp4", Some(".mp4")),
            ("audio/mpeg", Some(".m2a")),
            ("application/x-unknown", None),
        ] {
            assert_eq!(to_extension(mime).as_deref(), expected, "{mime}");
        }
        assert!(is_image("IMAGE/png") && !is_image("video/mp4") && !is_image("ima"));
    }
}
