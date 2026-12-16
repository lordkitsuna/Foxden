//! `clean_name`: the search key Jellyfin stores as `CleanName`, and the
//! `RemoveDiacritics` it is built on.

use crate::diacritics_table::REPLACEMENTS;

/// Jellyfin's `GetCleanValue`: diacritics replaced (`RemoveDiacritics`,
/// the Diacritics 4.0.17 tables, plus dropping U+FFFD) and lowercased.
/// Used for item clean names and for search terms.
#[must_use]
pub fn clean_name(text: &str) -> String {
    remove_diacritics(text).to_lowercase()
}

/// Jellyfin's `RemoveDiacritics`: the Diacritics 4.0.17 replacements, and
/// U+FFFD dropped.
#[must_use]
pub fn remove_diacritics(text: &str) -> String {
    let mut replaced = String::with_capacity(text.len());
    for character in text.chars() {
        if character == '\u{fffd}' {
            continue;
        }
        match REPLACEMENTS.binary_search_by(|replacement| replacement.from.cmp(&character)) {
            Ok(index) => replaced.push_str(REPLACEMENTS[index].to),
            Err(_) => replaced.push(character),
        }
    }
    replaced
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removes_diacritics_and_lowercases() {
        assert_eq!(clean_name("Amélie"), "amelie");
        // Only lowercase `æ` is in the tables and replacing comes before
        // lowercasing, so Jellyfin keeps `Æ` (as `æ`).
        assert_eq!(clean_name("Ærø Café"), "æro cafe");
        assert_eq!(clean_name("Übermensch"), "ubermensch");
        assert_eq!(clean_name("Straße"), "straße");
        assert_eq!(clean_name("Łódź"), "lodz");
        assert_eq!(clean_name("100% Wolf"), "100% wolf");
        assert_eq!(clean_name("進撃の巨人"), "進撃の巨人");
        assert_eq!(clean_name("bad\u{fffd}byte"), "badbyte");
    }

    #[test]
    fn table_is_sorted_for_binary_search() {
        for pair in REPLACEMENTS.windows(2) {
            assert!(
                pair[0].from < pair[1].from,
                "{:?} before {:?}",
                pair[0].from,
                pair[1].from
            );
        }
    }
}
