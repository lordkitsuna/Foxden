//! Versions by file name (ADR 0080): a video named as another video in
//! its folder with ` - {name}` before the extension is a version of that
//! one (`Movie (2020) - 2160p.mkv` beside `Movie (2020).mkv`). Denkeeper
//! names its extra versions' files so; Plex and Jellyfin group a movie's
//! versions by the same ending.

use foxden_core::ordinal_ignore_case;

/// What comes between a main file's stem and a version's name.
const SEPARATOR: &str = " - ";

/// The version name in `stem` when it is `main_stem` (any letter case)
/// followed by ` - ` and a name: `None` for the main file itself or any
/// other file.
#[must_use]
pub fn version_name<'a>(main_stem: &str, stem: &'a str) -> Option<&'a str> {
    let rest = strip_prefix_ignore_case(stem, main_stem)?;
    let name = rest.strip_prefix(SEPARATOR)?.trim();
    (!name.is_empty()).then_some(name)
}

/// For each of `stems` (the video files of one folder, without their
/// extensions), the index of the stem it is a version of, or `None` for
/// a main file. A version belongs to the shortest stem it extends, so
/// `A - x - y` beside `A` and `A - x` is a version of `A` (named
/// `x - y`) and every group has one main file.
#[must_use]
pub fn main_files(stems: &[&str]) -> Vec<Option<usize>> {
    let mut mains = Vec::with_capacity(stems.len());
    for (index, stem) in stems.iter().enumerate() {
        let mut main: Option<usize> = None;
        for (candidate, main_stem) in stems.iter().enumerate() {
            if candidate == index || version_name(main_stem, stem).is_none() {
                continue;
            }
            if main.is_none_or(|found| main_stem.len() < stems[found].len()) {
                main = Some(candidate);
            }
        }
        mains.push(main);
    }
    mains
}

/// `text` without `prefix` at its start, compared character by character
/// ignoring case as .NET's ordinal ignore case does.
fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let mut characters = text.char_indices();
    for expected in prefix.chars() {
        let (_, actual) = characters.next()?;
        if !ordinal_ignore_case::eq(
            actual.encode_utf8(&mut [0; 4]),
            expected.encode_utf8(&mut [0; 4]),
        ) {
            return None;
        }
    }
    Some(characters.next().map_or("", |(at, _)| &text[at..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_the_main_name_with_an_ending() {
        assert_eq!(
            version_name("Movie (2020)", "Movie (2020) - 2160p"),
            Some("2160p")
        );
        assert_eq!(
            version_name("Show - S01E01", "show - s01e01 - Dub"),
            Some("Dub")
        );
        assert_eq!(
            version_name("Movie (2020)", "Movie (2020) - Remux (Director_Cut)"),
            Some("Remux (Director_Cut)")
        );
        assert_eq!(version_name("Movie (2020)", "Movie (2020)"), None);
        assert_eq!(version_name("Movie (2020)", "Movie (2020) 2160p"), None);
        assert_eq!(version_name("Movie (2020)", "Movie (2020) - "), None);
        assert_eq!(version_name("Movie (2020)", "Movie (2020)-trailer"), None);
        assert_eq!(version_name("Movie", "Other - 4K"), None);
        assert_eq!(version_name("Émile", "ÉMILE - 4K"), Some("4K"));
    }

    #[test]
    fn versions_join_the_shortest_main_file() {
        let stems = [
            "Movie (2020) - 2160p",
            "Movie (2020)",
            "Movie (2020) - Cut - 2160p",
            "Other (2021)",
            "Movie (2020) - Cut",
        ];
        assert_eq!(main_files(&stems), [Some(1), None, Some(1), None, Some(1)]);
    }

    #[test]
    fn a_version_without_its_main_file_stands_alone() {
        assert_eq!(main_files(&["Show - S01E01 - Dub"]), [None]);
        assert_eq!(
            main_files(&["Show - S01E01 - Dub", "Show - S01E02"]),
            [None, None]
        );
    }
}
