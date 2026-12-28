//! Extras by folder or file name (Jellyfin's `NamingOptions` conventions;
//! the *arr apps don't manage extras). See docs/arr-layout.md.

use foxden_core::ExtraType;

use crate::extensions;

/// Extras folder names (case-insensitive) and what they hold.
const FOLDERS: &[(&str, ExtraType)] = &[
    ("trailers", ExtraType::Trailer),
    ("backdrops", ExtraType::ThemeVideo),
    ("theme-music", ExtraType::ThemeSong),
    ("behind the scenes", ExtraType::BehindTheScenes),
    ("deleted scenes", ExtraType::DeletedScene),
    ("interviews", ExtraType::Interview),
    ("scenes", ExtraType::Scene),
    ("samples", ExtraType::Sample),
    ("shorts", ExtraType::Short),
    ("featurettes", ExtraType::Featurette),
    ("clips", ExtraType::Clip),
    ("extras", ExtraType::Unknown),
    ("extra", ExtraType::Unknown),
    ("other", ExtraType::Unknown),
];

/// Jellyfin's `ExtraRuleType.Suffix` rules (all for videos), in its
/// order: the file's stem, digits at its end left out (`-trailer2`), ends
/// with the suffix (case-insensitive).
const VIDEO_SUFFIXES: &[(&str, ExtraType)] = &[
    ("-trailer", ExtraType::Trailer),
    (".trailer", ExtraType::Trailer),
    ("_trailer", ExtraType::Trailer),
    ("- trailer", ExtraType::Trailer),
    ("-sample", ExtraType::Sample),
    (".sample", ExtraType::Sample),
    ("_sample", ExtraType::Sample),
    ("- sample", ExtraType::Sample),
    ("-scene", ExtraType::Scene),
    ("-clip", ExtraType::Clip),
    ("-interview", ExtraType::Interview),
    ("-behindthescenes", ExtraType::BehindTheScenes),
    ("-deleted", ExtraType::DeletedScene),
    ("-deletedscene", ExtraType::DeletedScene),
    ("-featurette", ExtraType::Featurette),
    ("-short", ExtraType::Short),
    ("-extra", ExtraType::Unknown),
    ("-other", ExtraType::Unknown),
];

/// The extra type of every media file inside a folder named `folder_name`,
/// or `None` if it is not an extras folder.
#[must_use]
pub fn folder_extra_type(folder_name: &str) -> Option<ExtraType> {
    FOLDERS
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(folder_name))
        .map(|(_, extra_type)| *extra_type)
}

/// The extra type of a single file by its own name: `trailer.<video>`,
/// `sample.<video>`, `theme.<audio>`, or a video whose stem ends with one
/// of Jellyfin's suffixes (`Movie (2020)-trailer.mkv`,
/// `Movie (2020).sample2.mkv`), names compared ignoring case
/// (`ExtraRuleResolver`).
#[must_use]
pub fn file_extra_type(file_name: &str) -> Option<ExtraType> {
    let stem = extensions::stem(file_name);
    if extensions::is_video(file_name) {
        if stem.eq_ignore_ascii_case("trailer") {
            return Some(ExtraType::Trailer);
        }
        if stem.eq_ignore_ascii_case("sample") {
            return Some(ExtraType::Sample);
        }
    }
    if extensions::is_audio(file_name) && stem.eq_ignore_ascii_case("theme") {
        return Some(ExtraType::ThemeSong);
    }
    if extensions::is_video(file_name) {
        return suffix_extra_type(stem);
    }
    None
}

/// The extra type of the first suffix rule `stem` matches.
fn suffix_extra_type(stem: &str) -> Option<ExtraType> {
    let trimmed = stem
        .trim_end_matches(|character: char| character.is_ascii_digit())
        .as_bytes();
    for (suffix, extra_type) in VIDEO_SUFFIXES {
        let suffix = suffix.as_bytes();
        let ends_with = trimmed.len() >= suffix.len()
            && trimmed[trimmed.len() - suffix.len()..].eq_ignore_ascii_case(suffix);
        if ends_with {
            return Some(*extra_type);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders() {
        assert_eq!(folder_extra_type("Trailers"), Some(ExtraType::Trailer));
        assert_eq!(
            folder_extra_type("Behind The Scenes"),
            Some(ExtraType::BehindTheScenes)
        );
        assert_eq!(folder_extra_type("theme-music"), Some(ExtraType::ThemeSong));
        assert_eq!(folder_extra_type("Extras"), Some(ExtraType::Unknown));
        assert_eq!(folder_extra_type("Season 01"), None);
    }

    #[test]
    fn files() {
        assert_eq!(file_extra_type("trailer.mkv"), Some(ExtraType::Trailer));
        assert_eq!(file_extra_type("Sample.mp4"), Some(ExtraType::Sample));
        assert_eq!(file_extra_type("theme.mp3"), Some(ExtraType::ThemeSong));
        assert_eq!(file_extra_type("theme.mkv"), None);
    }

    #[test]
    fn suffixes() {
        for (name, expected) in [
            ("Movie (2020)-trailer.mkv", Some(ExtraType::Trailer)),
            ("Movie (2020).Trailer.mp4", Some(ExtraType::Trailer)),
            ("Movie (2020)_trailer2.mkv", Some(ExtraType::Trailer)),
            ("Movie (2020) - Trailer 2.mkv", None),
            ("Movie (2020) - trailer.mkv", Some(ExtraType::Trailer)),
            ("Movie (2020) trailer.mkv", None),
            ("Movie (2020).sample.mkv", Some(ExtraType::Sample)),
            ("Movie (2020)-scene1.mkv", Some(ExtraType::Scene)),
            ("Movie (2020)-clip.mkv", Some(ExtraType::Clip)),
            ("Movie (2020)-interview.mkv", Some(ExtraType::Interview)),
            (
                "Movie (2020)-BehindTheScenes.mkv",
                Some(ExtraType::BehindTheScenes),
            ),
            ("Movie (2020)-deleted.mkv", Some(ExtraType::DeletedScene)),
            (
                "Movie (2020)-deletedscene.mkv",
                Some(ExtraType::DeletedScene),
            ),
            ("Movie (2020)-featurette.mkv", Some(ExtraType::Featurette)),
            ("Movie (2020)-short.mkv", Some(ExtraType::Short)),
            ("Movie (2020)-extra.mkv", Some(ExtraType::Unknown)),
            ("Movie (2020)-other.mkv", Some(ExtraType::Unknown)),
            ("Movie (2020)-trailer.mp3", None),
            ("Movie (2020)-trailer.srt", None),
            ("Movie (2020).mkv", None),
            ("Movie (2020) - 2160p.mkv", None),
            ("Short Circuit (1986).mkv", None),
        ] {
            assert_eq!(file_extra_type(name), expected, "{name}");
        }
    }
}
