//! Versions by file name (ADR 0080): a video named as another video in
//! its folder with ` - {name}` before the extension is a version of that
//! one (`Movie (2020) - 2160p.mkv` beside `Movie (2020).mkv`). Denkeeper
//! names its extra versions' files so; Plex and Jellyfin group a movie's
//! versions by the same ending.

use std::collections::HashMap;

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
    // A main stem is a stem's start up to a ` - `, ignoring case: each
    // stem looks up its starts by their folded text instead of trying
    // every other stem.
    let mut by_folded: HashMap<String, Vec<usize>> = HashMap::with_capacity(stems.len());
    for (index, stem) in stems.iter().enumerate() {
        by_folded
            .entry(ordinal_ignore_case::fold(stem))
            .or_default()
            .push(index);
    }
    let mut mains = Vec::with_capacity(stems.len());
    for (index, stem) in stems.iter().enumerate() {
        let mut main: Option<usize> = None;
        for start in separator_positions(stem) {
            let folded = ordinal_ignore_case::fold(&stem[..start]);
            let Some(candidates) = by_folded.get(&folded) else {
                continue;
            };
            for &candidate in candidates {
                if candidate == index || version_name(stems[candidate], stem).is_none() {
                    continue;
                }
                // The shortest; of equal ones the first, as listed.
                let better = main.is_none_or(|found| {
                    let (length, found_length) = (stems[candidate].len(), stems[found].len());
                    length < found_length || (length == found_length && candidate < found)
                });
                if better {
                    main = Some(candidate);
                }
            }
        }
        mains.push(main);
    }
    mains
}

/// Where ` - ` starts in `stem` (overlapping ones included).
fn separator_positions(stem: &str) -> Vec<usize> {
    let mut positions = Vec::new();
    for (start, window) in stem.as_bytes().windows(SEPARATOR.len()).enumerate() {
        if window == SEPARATOR.as_bytes() {
            positions.push(start);
        }
    }
    positions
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

    /// `main_files` as it was: every stem tried against every other.
    fn tried_pairwise(stems: &[&str]) -> Vec<Option<usize>> {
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

    #[test]
    fn looking_up_starts_finds_what_pairs_found() {
        let stems = [
            "Movie (2020) - 2160p",
            "movie (2020)",
            "Movie (2020)",
            "MOVIE (2020) - Cut - 2160p",
            "Movie (2020) - Cut",
            "Movie (2020) -  ",
            "Movie (2020) - - Dub",
            "Movie (2020) -",
            "",
            " - Lone",
            " - ",
            "Émile",
            "émile - 4K",
            "Show - S01E01",
            "Show - S01E01 - Dub",
            "show - s01e01 - dub",
            "Show",
            "Other (2021) - x",
        ];
        assert_eq!(main_files(&stems), tried_pairwise(&stems));
        assert_eq!(main_files(&[]), Vec::<Option<usize>>::new());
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
