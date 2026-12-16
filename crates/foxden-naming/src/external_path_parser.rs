//! `ExternalPathParser` and `MediaInfoResolver.GetExternalFiles`
//! (Jellyfin 10.11): which files next to a video are its external
//! subtitle (or audio) files, and next to a track its lyrics files, and what their names say: language, title
//! and the default, forced and hearing-impaired flags.
//!
//! Unlike `SubtitleSidecar` (the *arr naming, docs/arr-layout.md), this is
//! the server's own reading, which decides the external streams' fields.

use foxden_core::localization;
use foxden_core::ordinal_ignore_case;

use crate::extensions;

/// `NamingOptions.MediaFlagDelimiters`.
const FLAG_DELIMITERS: &[char] = &['.'];
/// `NamingOptions.MediaDefaultFlags` (found anywhere in a token).
const DEFAULT_FLAGS: &[&str] = &["default"];
/// `NamingOptions.MediaForcedFlags` (found anywhere in a token).
const FORCED_FLAGS: &[&str] = &["foreign", "forced"];
/// `NamingOptions.MediaHearingImpairedFlags` (whole tokens).
const HEARING_IMPAIRED_FLAGS: &[&str] = &["cc", "hi", "sdh"];

/// What an external file is looked for as (`DlnaProfileType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExternalKind {
    Subtitle,
    Audio,
    /// A track's lyrics.
    Lyric,
}

/// The flags an external file's name sets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExternalFlags {
    pub is_default: bool,
    pub is_forced: bool,
    pub is_hearing_impaired: bool,
}

/// `ExternalPathParserResult`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalFile {
    pub path: String,
    /// A culture's name when it has a `-` (`pt-br`), else its first
    /// three-letter code.
    pub language: Option<String>,
    pub title: Option<String>,
    pub flags: ExternalFlags,
}

/// `ExternalPathParser.ParseFile`: `None` unless `path` has an extension
/// of `kind`; `extra` is the part of the name after the video's.
#[must_use]
pub fn parse_file(path: &str, extra: &str, kind: ExternalKind) -> Option<ExternalFile> {
    let matches_kind = match kind {
        ExternalKind::Subtitle => extensions::is_subtitle(path),
        ExternalKind::Audio => extensions::is_audio(path),
        ExternalKind::Lyric => extensions::is_lyric(path),
    };
    if path.is_empty() || !matches_kind {
        return None;
    }
    let mut file = ExternalFile {
        path: path.to_owned(),
        ..ExternalFile::default()
    };
    if extra.is_empty() {
        return Some(file);
    }
    for separator in FLAG_DELIMITERS {
        let mut rest = extra;
        let mut title = String::new();
        while let Some(last) = rest.rfind(*separator) {
            let slice = &rest[last..];
            let token = &slice[separator.len_utf8()..];
            rest = &rest[..last];
            read_token(&mut file, token, slice, &mut title);
        }
        file.title = title
            .chars()
            .next()
            .map(|first| title[first.len_utf8()..].to_owned());
    }
    Some(file)
}

/// One `.token` from the end of the name: a flag, the language, or part
/// of the title (`slice` is the token with its separator).
fn read_token(file: &mut ExternalFile, token: &str, slice: &str, title: &mut String) {
    let contains_any =
        |flags: &[&str]| flags.iter().any(|flag| contains_ignoring_case(token, flag));
    if contains_any(DEFAULT_FLAGS) {
        file.flags.is_default = true;
        return;
    }
    if contains_any(FORCED_FLAGS) {
        file.flags.is_forced = true;
        return;
    }
    let culture = localization::find_language(token);
    let code = culture.and_then(|culture| {
        if culture.name.contains('-') {
            Some(culture.name.clone())
        } else {
            culture.three_letter_names.first().cloned()
        }
    });
    if culture.is_some() && file.language.is_none() {
        file.language = code;
    } else if culture.is_some() && file.language.as_deref() == Some("hin") {
        // "hi" is Hindi and the hearing-impaired flag: Hindi only when no
        // other language follows.
        file.flags.is_hearing_impaired = true;
        file.language = code;
    } else if HEARING_IMPAIRED_FLAGS
        .iter()
        .any(|flag| ordinal_ignore_case::eq(token, flag))
    {
        file.flags.is_hearing_impaired = true;
    } else {
        title.insert_str(0, slice);
    }
}

/// `text.Contains(needle, StringComparison.OrdinalIgnoreCase)`.
fn contains_ignoring_case(text: &str, needle: &str) -> bool {
    ordinal_ignore_case::fold(text).contains(&ordinal_ignore_case::fold(needle))
}

/// `GetExternalFiles`: of `candidates` (the files of the video's folder and
/// of its internal metadata folder), those whose name without extension is
/// the video's (`video_path`), ignoring case, alone or followed by a flag
/// delimiter, and with an extension of `kind`; in the order given (the
/// caller sorts each folder's listing, `DirectoryService.GetFilePaths`).
#[must_use]
pub fn external_files(
    video_path: &str,
    candidates: &[String],
    kind: ExternalKind,
) -> Vec<ExternalFile> {
    let prefix: Vec<char> = stem_of(video_path).chars().collect();
    let mut found = Vec::new();
    for candidate in candidates {
        if candidate == video_path {
            continue;
        }
        let stem = stem_of(candidate);
        let mut characters = stem.char_indices();
        let mut matched = true;
        for expected in &prefix {
            match characters.next() {
                Some((_, actual))
                    if ordinal_ignore_case::eq(
                        actual.encode_utf8(&mut [0; 4]),
                        expected.encode_utf8(&mut [0; 4]),
                    ) => {}
                _ => {
                    matched = false;
                    break;
                }
            }
        }
        if !matched {
            continue;
        }
        let extra = match characters.next() {
            None => "",
            Some((at, next)) if FLAG_DELIMITERS.contains(&next) => &stem[at..],
            Some(_) => continue,
        };
        if let Some(file) = parse_file(candidate, extra, kind) {
            found.push(file);
        }
    }
    found
}

/// `Path.GetFileNameWithoutExtension`.
fn stem_of(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) => &name[..dot],
        None => name,
    }
}

#[cfg(test)]
mod tests {
    use super::ExternalFile;
    use super::ExternalFlags;
    use super::ExternalKind;

    #[test]
    fn extensions_by_kind() {
        for path in [
            "",
            "MyVideo.aa",
            "MyVideo.aac",
            "MyVideo.flac",
            "MyVideo.mka",
            "MyVideo.m4v",
        ] {
            assert_eq!(
                super::parse_file(path, "", ExternalKind::Subtitle),
                None,
                "{path}"
            );
        }
        for path in [
            "MyVideo.ass",
            "MyVideo.mks",
            "MyVideo.sami",
            "MyVideo.srt",
            "MyVideo.vtt",
        ] {
            let parsed = super::parse_file(path, "", ExternalKind::Subtitle).expect("subtitle");
            assert_eq!(parsed.path, path);
        }
        for path in [
            "",
            "MyVideo.ass",
            "MyVideo.mks",
            "MyVideo.sami",
            "MyVideo.srt",
            "MyVideo.m4v",
        ] {
            assert_eq!(
                super::parse_file(path, "", ExternalKind::Audio),
                None,
                "{path}"
            );
        }
        for path in [
            "MyVideo.aa",
            "MyVideo.aac",
            "MyVideo.flac",
            "MyVideo.m4a",
            "MyVideo.mka",
            "MyVideo.mp3",
        ] {
            assert!(
                super::parse_file(path, "", ExternalKind::Audio).is_some(),
                "{path}"
            );
        }
    }

    /// A `ParseFile_ExtraTokens_ParseToValues` case: tokens, title,
    /// language and the default, forced and hearing-impaired flags.
    struct TokenCase(
        &'static str,
        Option<&'static str>,
        Option<&'static str>,
        [bool; 3],
    );

    const NONE: [bool; 3] = [false; 3];

    /// Jellyfin's cases, with the real culture list (French's first
    /// three-letter code is `fra`; the test's mock lists `fre` first).
    const TOKEN_CASES: &[TokenCase] = &[
        TokenCase("", None, None, NONE),
        TokenCase(".default", None, None, [true, false, false]),
        TokenCase(".forced", None, None, [false, true, false]),
        TokenCase(".foreign", None, None, [false, true, false]),
        TokenCase(".default.forced", None, None, [true, true, false]),
        TokenCase(".forced.default", None, None, [true, true, false]),
        TokenCase(".DEFAULT.FORCED", None, None, [true, true, false]),
        TokenCase(".en", None, Some("eng"), NONE),
        TokenCase(".EN", None, Some("eng"), NONE),
        TokenCase(".hi", None, Some("hin"), NONE),
        TokenCase(".fr.en", Some("fr"), Some("eng"), NONE),
        TokenCase(".en.fr", Some("en"), Some("fra"), NONE),
        TokenCase(".title.en.fr", Some("title.en"), Some("fra"), NONE),
        TokenCase(".Title Goes Here", Some("Title Goes Here"), None, NONE),
        TokenCase(
            ".Title.with.Separator",
            Some("Title.with.Separator"),
            None,
            NONE,
        ),
        TokenCase(
            ".title.en.default.forced",
            Some("title"),
            Some("eng"),
            [true, true, false],
        ),
        TokenCase(
            ".forced.default.en.title",
            Some("title"),
            Some("eng"),
            [true, true, false],
        ),
        TokenCase(
            ".sdh.en.title",
            Some("title"),
            Some("eng"),
            [false, false, true],
        ),
        TokenCase(
            ".en.cc.title",
            Some("title"),
            Some("eng"),
            [false, false, true],
        ),
        TokenCase(
            ".hi.en.title",
            Some("title"),
            Some("eng"),
            [false, false, true],
        ),
        TokenCase(
            ".en.hi.title",
            Some("title"),
            Some("eng"),
            [false, false, true],
        ),
        TokenCase(
            ".Subs for Chinese Audio.eng",
            Some("Subs for Chinese Audio"),
            Some("eng"),
            NONE,
        ),
    ];

    #[test]
    fn tokens() {
        for TokenCase(tokens, title, language, [is_default, is_forced, is_hearing_impaired]) in
            TOKEN_CASES
        {
            let path = format!("My.Video{tokens}.srt");
            let parsed =
                super::parse_file(&path, tokens, ExternalKind::Subtitle).expect("subtitle");
            let expected = ExternalFile {
                path,
                language: language.map(str::to_owned),
                title: title.map(str::to_owned),
                flags: ExternalFlags {
                    is_default: *is_default,
                    is_forced: *is_forced,
                    is_hearing_impaired: *is_hearing_impaired,
                },
            };
            assert_eq!(parsed, expected, "{tokens}");
        }
    }

    /// Jellyfin's `GetExternalFiles_NameMatching_*`.
    #[test]
    fn name_matching() {
        let matching: &[(&str, &str, Option<&str>)] = &[
            ("My.Video.mkv", "My.Video.srt", None),
            ("My.Video.mkv", "My.Video.en.srt", Some("eng")),
            (
                "Example Movie (2021).mp4",
                "Example Movie (2021).English.Srt",
                Some("eng"),
            ),
            (
                "[LTDB] Who Framed Roger Rabbit (1998) - [Bluray-1080p].mkv",
                "[LTDB] Who Framed Roger Rabbit (1998) - [Bluray-1080p].en.srt",
                Some("eng"),
            ),
        ];
        for (movie, file, language) in matching {
            let video = format!("/video/{movie}");
            let candidates = [video.clone(), format!("/video/{file}")];
            let found = super::external_files(&video, &candidates, ExternalKind::Subtitle);
            assert_eq!(found.len(), 1, "{file} belongs to {movie}");
            assert_eq!(found[0].path, candidates[1]);
            assert_eq!(found[0].language.as_deref(), *language, "{file}");
        }
        for file in [
            "cover.jpg",
            "My.Video.mp3",
            "My.Video.png",
            "My.Video.txt",
            "My.Video Sequel.srt",
            "Some.Other.Video.srt",
        ] {
            let candidates = [format!("/video/{file}")];
            assert!(
                super::external_files("/video/My.Video.mkv", &candidates, ExternalKind::Subtitle)
                    .is_empty(),
                "{file} is not a subtitle of My.Video.mkv"
            );
        }
        let audio = [
            String::from("/video/My.Video.mp3"),
            String::from("/video/My.Video.srt"),
        ];
        let found = super::external_files("/video/My.Video.mkv", &audio, ExternalKind::Audio);
        assert_eq!(found.len(), 1, "only the audio file");
    }

    #[test]
    fn a_tracks_lyrics_files() {
        let candidates = [
            String::from("/music/01 Song.flac"),
            String::from("/music/01 Song.en.lrc"),
            String::from("/music/01 Song.txt"),
            String::from("/music/01 Song (live).lrc"),
            String::from("/music/01 Song.jpg"),
        ];
        let found = super::external_files("/music/01 Song.flac", &candidates, ExternalKind::Lyric);
        let paths: Vec<&str> = found.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["/music/01 Song.en.lrc", "/music/01 Song.txt"]);
        assert_eq!(found[0].language.as_deref(), Some("eng"), "{found:?}");
    }
}
