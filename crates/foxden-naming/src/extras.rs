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
/// `sample.<video>`, `theme.<audio>`.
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
        assert_eq!(file_extra_type("Movie (2020)-trailer.mkv"), None);
    }
}
