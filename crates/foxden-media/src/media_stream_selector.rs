//! `MediaStreamSelector`: the default audio and subtitle streams for a
//! user's language preferences and subtitle mode, and the subtitle scores
//! decisions break ties with.

use std::collections::BTreeMap;

use foxden_core::MediaStream;
use foxden_core::MediaStreamType;

use crate::subtitle_format;

/// `SubtitlePlaybackMode`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SubtitleMode {
    Default,
    Always,
    OnlyForced,
    None,
    Smart,
}

impl SubtitleMode {
    /// The mode named `name` (Jellyfin's names, ignoring case).
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        [
            ("Default", Self::Default),
            ("Always", Self::Always),
            ("OnlyForced", Self::OnlyForced),
            ("None", Self::None),
            ("Smart", Self::Smart),
        ]
        .into_iter()
        .find(|(text, _)| text.eq_ignore_ascii_case(name))
        .map(|(_, mode)| mode)
    }
}

/// `GetDefaultAudioStreamIndex`: the best-scored audio stream, or the
/// best-scored default one when the user plays default tracks.
#[must_use]
pub fn default_audio_stream_index(
    streams: &[MediaStream],
    languages: &[String],
    prefer_default_track: bool,
) -> Option<i32> {
    let sorted = sorted_streams(streams, MediaStreamType::Audio, languages);
    let default = sorted
        .iter()
        .find(|stream| stream.flags.is_default)
        .filter(|_| prefer_default_track);
    default
        .or_else(|| sorted.first())
        .map(|stream| stream.index)
}

/// `GetDefaultSubtitleStreamIndex`.
#[must_use]
pub fn default_subtitle_stream_index(
    streams: &[MediaStream],
    languages: &[String],
    mode: SubtitleMode,
    audio_language: Option<&str>,
) -> Option<i32> {
    if mode == SubtitleMode::None {
        return None;
    }
    let matches = |stream: &MediaStream| matches_language(stream, languages);
    // External, then default, then the preferred language, forced last.
    let mut sorted: Vec<&MediaStream> = subtitles(streams).collect();
    sorted.sort_by_key(|stream| {
        let forced = stream.flags.is_forced;
        std::cmp::Reverse((
            stream.is_external,
            stream.flags.is_default,
            !forced && matches(stream),
            forced && matches(stream),
            forced && is_undefined(stream.language.as_deref()),
            forced,
        ))
    });
    let chosen = match mode {
        SubtitleMode::Default => sorted
            .iter()
            .copied()
            .find(|stream| stream.is_external || stream.flags.is_default || stream.flags.is_forced),
        SubtitleMode::Smart if !prefers(languages, audio_language) => {
            sorted.iter().copied().find(|stream| matches(stream))
        }
        SubtitleMode::Always => sorted
            .iter()
            .copied()
            .find(|stream| !stream.flags.is_forced && matches(stream))
            .or_else(|| only_forced(&sorted, languages).first().copied()),
        SubtitleMode::Smart | SubtitleMode::OnlyForced => {
            only_forced(&sorted, languages).first().copied()
        }
        SubtitleMode::None => None,
    };
    chosen.map(|stream| stream.index)
}

/// `SetSubtitleStreamScores`: the scores of the subtitle streams the mode
/// would consider, by stream index. (In `Always` mode Jellyfin scores
/// only the full subtitles in a preferred language, never falling back
/// to forced ones.)
#[must_use]
pub fn subtitle_stream_scores(
    streams: &[MediaStream],
    languages: &[String],
    mode: SubtitleMode,
    audio_language: Option<&str>,
) -> BTreeMap<i32, i32> {
    let sorted = sorted_streams(streams, MediaStreamType::Subtitle, languages);
    let matches = |stream: &&MediaStream| matches_language(stream, languages);
    let considered: Vec<&MediaStream> = match mode {
        SubtitleMode::None => Vec::new(),
        SubtitleMode::Default => sorted
            .into_iter()
            .filter(|stream| {
                stream.is_external || stream.flags.is_default || stream.flags.is_forced
            })
            .collect(),
        SubtitleMode::Smart if !prefers(languages, audio_language) => {
            sorted.into_iter().filter(matches).collect()
        }
        SubtitleMode::Always => sorted
            .into_iter()
            .filter(|stream| !stream.flags.is_forced && matches(stream))
            .collect(),
        SubtitleMode::Smart | SubtitleMode::OnlyForced => only_forced(&sorted, languages),
    };
    considered
        .into_iter()
        .map(|stream| (stream.index, stream_score(stream, languages)))
        .collect()
}

fn subtitles(streams: &[MediaStream]) -> impl Iterator<Item = &MediaStream> {
    streams
        .iter()
        .filter(|stream| stream.kind == MediaStreamType::Subtitle)
}

/// `GetSortedStreams`: the streams of `kind`, best score first.
fn sorted_streams<'s>(
    streams: &'s [MediaStream],
    kind: MediaStreamType,
    languages: &[String],
) -> Vec<&'s MediaStream> {
    let mut sorted: Vec<&MediaStream> = streams
        .iter()
        .filter(|stream| stream.kind == kind)
        .collect();
    sorted.sort_by_key(|stream| std::cmp::Reverse(stream_score(stream, languages)));
    sorted
}

/// Whether `audio_language` is one of the preferred languages.
fn prefers(languages: &[String], audio_language: Option<&str>) -> bool {
    audio_language.is_some_and(|audio| {
        languages
            .iter()
            .any(|language| language.eq_ignore_ascii_case(audio))
    })
}

/// `MatchesPreferredLanguage`: any language without preferences.
fn matches_language(stream: &MediaStream, languages: &[String]) -> bool {
    languages.is_empty() || prefers(languages, stream.language.as_deref())
}

/// `IsLanguageUndefined`.
fn is_undefined(language: Option<&str>) -> bool {
    let Some(language) = language.filter(|language| !language.is_empty()) else {
        return true;
    };
    ["und", "unknown", "undetermined", "mul", "zxx"]
        .iter()
        .any(|placeholder| language.eq_ignore_ascii_case(placeholder))
}

/// `BehaviorOnlyForced`: forced subtitles in a preferred or undefined
/// language, preferred first.
fn only_forced<'s>(sorted: &[&'s MediaStream], languages: &[String]) -> Vec<&'s MediaStream> {
    let mut forced: Vec<&MediaStream> = sorted
        .iter()
        .copied()
        .filter(|stream| {
            stream.flags.is_forced
                && (matches_language(stream, languages) || is_undefined(stream.language.as_deref()))
        })
        .collect();
    forced.sort_by_key(|stream| {
        std::cmp::Reverse((
            matches_language(stream, languages),
            is_undefined(stream.language.as_deref()),
        ))
    });
    forced
}

/// `GetStreamScore`: the language's rank, then forced, default, external
/// support, text and external flags as digits.
fn stream_score(stream: &MediaStream, languages: &[String]) -> i32 {
    let rank = stream.language.as_deref().and_then(|language| {
        languages
            .iter()
            .position(|preferred| preferred.eq_ignore_ascii_case(language))
    });
    let mut score = rank.map_or(1, |rank| 101 - i32::try_from(rank).unwrap_or(100));
    let supports_external = stream.is_external
        || subtitle_format::is_text_subtitle_stream(stream)
        || subtitle_format::is_pgs_subtitle_stream(stream);
    for flag in [
        stream.flags.is_forced,
        stream.flags.is_default,
        supports_external,
        subtitle_format::is_text_subtitle_stream(stream),
        stream.is_external,
    ] {
        score = score * 10 + if flag { 2 } else { 1 };
    }
    score
}

#[cfg(test)]
mod tests {
    use foxden_core::MediaStream;
    use foxden_core::MediaStreamType;

    use super::SubtitleMode;

    fn stream(index: i32, kind: MediaStreamType, language: Option<&str>) -> MediaStream {
        let mut stream = MediaStream::new(index, kind);
        stream.language = language.map(str::to_owned);
        stream.codec = Some(
            if kind == MediaStreamType::Subtitle {
                "srt"
            } else {
                "aac"
            }
            .to_owned(),
        );
        stream
    }

    fn languages(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    #[test]
    fn scores() {
        let mut subtitle = stream(3, MediaStreamType::Subtitle, Some("ENG"));
        subtitle.flags.is_default = true;
        assert_eq!(
            super::stream_score(&subtitle, &languages(&["fre", "eng"])),
            10_012_221
        );
        subtitle.is_external = true;
        subtitle.flags.is_forced = true;
        assert_eq!(
            super::stream_score(&subtitle, &languages(&["eng"])),
            10_122_222
        );
        let audio = stream(1, MediaStreamType::Audio, None);
        assert_eq!(super::stream_score(&audio, &[]), 111_111);
    }

    #[test]
    fn default_audio() {
        let mut streams = vec![
            stream(1, MediaStreamType::Audio, Some("eng")),
            stream(2, MediaStreamType::Audio, Some("fre")),
            stream(3, MediaStreamType::Audio, Some("ger")),
        ];
        streams[2].flags.is_default = true;
        let french = languages(&["fre"]);
        assert_eq!(
            super::default_audio_stream_index(&streams, &french, false),
            Some(2)
        );
        assert_eq!(
            super::default_audio_stream_index(&streams, &french, true),
            Some(3),
            "the default track"
        );
        assert_eq!(
            super::default_audio_stream_index(&streams, &[], false),
            Some(3),
            "default scores higher"
        );
        streams[2].flags.is_default = false;
        assert_eq!(
            super::default_audio_stream_index(&streams, &[], true),
            Some(1),
            "first of equals"
        );
        assert_eq!(super::default_audio_stream_index(&[], &[], true), None);
    }

    fn subtitle_set() -> Vec<MediaStream> {
        let mut forced_english = stream(3, MediaStreamType::Subtitle, Some("eng"));
        forced_english.flags.is_forced = true;
        let full_english = stream(4, MediaStreamType::Subtitle, Some("eng"));
        let mut forced_unknown = stream(5, MediaStreamType::Subtitle, Some("und"));
        forced_unknown.flags.is_forced = true;
        let mut default_french = stream(6, MediaStreamType::Subtitle, Some("fre"));
        default_french.flags.is_default = true;
        vec![
            stream(1, MediaStreamType::Audio, Some("eng")),
            forced_english,
            full_english,
            forced_unknown,
            default_french,
        ]
    }

    #[test]
    fn default_subtitles() {
        let streams = subtitle_set();
        let english = languages(&["eng"]);
        let pick =
            |mode, audio| super::default_subtitle_stream_index(&streams, &english, mode, audio);
        assert_eq!(pick(SubtitleMode::None, None), None);
        assert_eq!(
            pick(SubtitleMode::Default, None),
            Some(6),
            "flagged default first"
        );
        assert_eq!(pick(SubtitleMode::Always, None), Some(4), "full English");
        assert_eq!(pick(SubtitleMode::OnlyForced, None), Some(3));
        assert_eq!(
            pick(SubtitleMode::Smart, Some("fre")),
            Some(4),
            "foreign audio"
        );
        assert_eq!(
            pick(SubtitleMode::Smart, Some("ENG")),
            Some(3),
            "own language: forced only"
        );
        let none_preferred = super::default_subtitle_stream_index(
            &streams,
            &languages(&["ger"]),
            SubtitleMode::OnlyForced,
            None,
        );
        assert_eq!(none_preferred, Some(5), "forced with an undefined language");
        let always = super::default_subtitle_stream_index(
            &streams[..4],
            &languages(&["ger"]),
            SubtitleMode::Always,
            None,
        );
        assert_eq!(always, Some(5), "falls back to forced");
        let external = {
            let mut streams = subtitle_set();
            streams[2].is_external = true;
            super::default_subtitle_stream_index(&streams, &english, SubtitleMode::Default, None)
        };
        assert_eq!(external, Some(4), "external first");
    }

    #[test]
    fn subtitle_scores() {
        let streams = subtitle_set();
        let english = languages(&["eng"]);
        let scored = |mode, audio| -> Vec<i32> {
            super::subtitle_stream_scores(&streams, &english, mode, audio)
                .into_keys()
                .collect()
        };
        assert!(scored(SubtitleMode::None, None).is_empty());
        assert_eq!(scored(SubtitleMode::Default, None), [3, 5, 6]);
        assert_eq!(scored(SubtitleMode::Always, None), [4]);
        assert_eq!(scored(SubtitleMode::OnlyForced, None), [3, 5]);
        assert_eq!(scored(SubtitleMode::Smart, Some("fre")), [3, 4]);
        assert_eq!(scored(SubtitleMode::Smart, Some("eng")), [3, 5]);
        let scores =
            super::subtitle_stream_scores(&streams, &english, SubtitleMode::OnlyForced, None);
        assert_eq!(scores[&3], 10_121_221);
        assert_eq!(
            SubtitleMode::from_name("onlyforced"),
            Some(SubtitleMode::OnlyForced)
        );
        assert_eq!(SubtitleMode::from_name("x"), None);
    }

    #[test]
    fn undefined_and_wildcard_languages() {
        let mut german = stream(3, MediaStreamType::Subtitle, Some("ger"));
        german.flags.is_forced = true;
        let mut multiple = stream(4, MediaStreamType::Subtitle, Some("mul"));
        multiple.flags.is_forced = true;
        let full = stream(5, MediaStreamType::Subtitle, Some("ger"));
        let streams = [german, multiple, full];
        let english = languages(&["eng"]);
        let pick = |languages: &[String], mode| {
            super::default_subtitle_stream_index(&streams, languages, mode, None)
        };
        assert_eq!(
            pick(&english, SubtitleMode::Default),
            Some(4),
            "undefined before other forced"
        );
        assert_eq!(
            pick(&english, SubtitleMode::OnlyForced),
            Some(4),
            "mul is undefined"
        );
        assert_eq!(
            pick(&[], SubtitleMode::Always),
            Some(5),
            "no preference takes any language"
        );
    }
}
