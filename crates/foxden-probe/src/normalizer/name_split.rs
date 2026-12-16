//! Splitting tag values into names: `Split`, `SplitDistinctArtists` and
//! `DistinctNames` in Jellyfin's `ProbeResultNormalizer`.

use foxden_core::ordinal_ignore_case;

/// `_basicDelimiters`.
pub const BASIC_DELIMITERS: &[char] = &['/', ';'];
/// `_nameDelimiters`.
pub const NAME_DELIMITERS: &[char] = &['/', ';', '|', '\\'];
/// `_genreDelimiters`.
pub const GENRE_DELIMITERS: &[char] = &['/', ';', ','];

/// Artist names containing a delimiter that must not be split.
const SPLIT_WHITELIST: [&str; 29] = [
    "AC/DC",
    "A/T/O/S",
    "As/Hi Soundworks",
    "Au/Ra",
    "Bremer/McCoy",
    "b/bqスタヂオ",
    "DOV/S",
    "DJ'TEKINA//SOMETHING",
    "IX/ON",
    "J-CORE SLi//CER",
    "M(a/u)SH",
    "Kaoru/Brilliance",
    "signum/ii",
    "Richiter(LORB/DUGEM DI BARAT)",
    "이달의 소녀 1/3",
    "R!N / Gemie",
    "LOONA 1/3",
    "LOONA / yyxy",
    "LOONA / ODD EYE CIRCLE",
    "K/DA",
    "22/7",
    "諭吉佳作/men",
    "//dARTH nULL",
    "Phantom/Ghost",
    "She/Her/Hers",
    "5/8erl in Ehr'n",
    "Smith/Kotzen",
    "We;Na",
    "LSR/CITY",
];

/// Whether a comma may separate names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Commas {
    Split,
    Keep,
}

/// `string.Split(delimiters, RemoveEmptyEntries | TrimEntries)`.
#[must_use]
pub fn split_trimmed(text: &str, delimiters: &[char]) -> Vec<String> {
    let mut parts = Vec::new();
    for part in text.split(delimiters) {
        let trimmed = part.trim();
        if !trimmed.is_empty() {
            parts.push(trimmed.to_owned());
        }
    }
    parts
}

/// `Split`: on the name delimiters, or on commas when allowed and there
/// are none of those.
#[must_use]
pub fn split_names(text: &str, commas: Commas) -> Vec<String> {
    if commas == Commas::Keep || text.contains(NAME_DELIMITERS) {
        split_trimmed(text, NAME_DELIMITERS)
    } else {
        split_trimmed(text, &[','])
    }
}

/// Whether "featuring" and "feat." separate artists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Featuring {
    Split,
    Keep,
}

/// `SplitDistinctArtists`: whitelisted names first, then the split names,
/// distinct by [`distinct_names`]. A whitelisted name is replaced by the
/// first delimiter (Jellyfin uses `|`, which leaves a "|" artist behind
/// when `|` is not a delimiter; ADR 0012).
#[must_use]
pub fn split_distinct_artists(
    text: &str,
    delimiters: &[char],
    featuring: Featuring,
) -> Vec<String> {
    let mut value = text.to_owned();
    if featuring == Featuring::Split {
        value = ordinal_ignore_case::replace(&value, " featuring ", " | ");
        value = ordinal_ignore_case::replace(&value, " feat. ", " | ");
    }
    let separator = delimiters.first().map_or_else(String::new, char::to_string);
    let mut artists = Vec::new();
    for name in SPLIT_WHITELIST {
        let replaced = ordinal_ignore_case::replace(&value, name, &separator);
        if !ordinal_ignore_case::eq(&replaced, &value) {
            artists.push(name.to_owned());
        }
        value = replaced;
    }
    artists.extend(split_trimmed(&value, delimiters));
    distinct_names(artists)
}

/// `DistinctNames`: the first of names equal after removing diacritics,
/// ignoring case.
#[must_use]
pub fn distinct_names(names: Vec<String>) -> Vec<String> {
    let mut seen = Vec::new();
    let mut distinct = Vec::new();
    for name in names {
        let key = ordinal_ignore_case::fold(&foxden_core::remove_diacritics(&name));
        if !seen.contains(&key) {
            seen.push(key);
            distinct.push(name);
        }
    }
    distinct
}

/// `Distinct(StringComparer.OrdinalIgnoreCase)`.
#[must_use]
pub fn distinct_ignore_case(names: Vec<String>) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::new();
    for name in names {
        if !distinct
            .iter()
            .any(|kept| ordinal_ignore_case::eq(kept, &name))
        {
            distinct.push(name);
        }
    }
    distinct
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_names() {
        assert_eq!(split_names("Rock, Pop", Commas::Split), ["Rock", "Pop"]);
        assert_eq!(
            split_names("Rock/Pop, Jazz", Commas::Split),
            ["Rock", "Pop, Jazz"]
        );
        assert_eq!(split_names("Smith, John", Commas::Keep), ["Smith, John"]);
    }

    #[test]
    fn artists() {
        let names = |text| split_distinct_artists(text, NAME_DELIMITERS, Featuring::Split);
        assert_eq!(names("AC/DC; Muse"), ["AC/DC", "Muse"]);
        assert_eq!(names("A feat. B featuring C"), ["A", "B", "C"]);
        assert_eq!(
            names("Beyoncé / Beyonce"),
            ["Beyoncé"],
            "diacritics ignored"
        );
        assert_eq!(
            split_distinct_artists("AC/DC; Muse", BASIC_DELIMITERS, Featuring::Keep),
            ["AC/DC", "Muse"],
            "no stray \"|\" artist (ADR 0012)"
        );
    }
}
