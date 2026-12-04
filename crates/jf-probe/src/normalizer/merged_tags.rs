//! `MergedTags`: tag dictionaries combined the way Jellyfin does, keys
//! compared with `OrdinalIgnoreCase` and later maps overriding earlier ones.

use std::collections::BTreeMap;

use jf_core::ordinal_ignore_case;

use crate::normalizer::tag_values;

/// Tags looked up ignoring case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergedTags {
    by_folded_key: BTreeMap<String, String>,
}

impl MergedTags {
    /// The tags of `maps` in order, a later key replacing an earlier one
    /// that differs only in case.
    #[must_use]
    pub fn new(maps: &[&BTreeMap<String, String>]) -> Self {
        let mut by_folded_key = BTreeMap::new();
        for map in maps {
            for (key, value) in *map {
                by_folded_key.insert(ordinal_ignore_case::fold(key), value.clone());
            }
        }
        Self { by_folded_key }
    }

    /// `TryGetValue`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.by_folded_key
            .get(&ordinal_ignore_case::fold(key))
            .map(String::as_str)
    }

    /// `GetFirstNotNullNorWhiteSpaceValue`: the first of `keys` whose value
    /// is not blank.
    #[must_use]
    pub fn first_non_blank(&self, keys: &[&str]) -> Option<&str> {
        for key in keys {
            if let Some(value) = self.get(key).filter(|value| !tag_values::is_blank(value)) {
                return Some(value);
            }
        }
        None
    }

    /// `GetDictionaryNumericValue`.
    #[must_use]
    pub fn number(&self, key: &str) -> Option<i32> {
        self.get(key).and_then(tag_values::parse_int)
    }
}
