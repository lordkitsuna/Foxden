//! `Translations`: the page's language and its strings, jellyfin-web's
//! own translations (`strings/`, `scripts/gen-web-strings.py`). The
//! language is the one the browser chose in our settings (`foxden_language`
//! cookie), else the first of `Accept-Language` we have, as
//! jellyfin-web's `loadTranslation` matches it (exact, then the base
//! language), else US English. A missing string falls back to US English,
//! then to its key.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::translation_table::TRANSLATIONS;

/// jellyfin-web's `FALLBACK_CULTURE`.
const FALLBACK: &str = "en-us";
/// Languages written right to left (jellyfin-web's `RTL_LANGS`).
const RIGHT_TO_LEFT: [&str; 4] = ["ar", "fa", "ur", "he"];

type Dictionary = HashMap<String, String>;

/// A language's strings.
#[derive(Debug, Clone, Copy)]
pub struct Translations {
    code: &'static str,
    strings: &'static Dictionary,
    fallback: &'static Dictionary,
}

impl Translations {
    /// The language for a browser: its `chosen` language, else the best of
    /// its `accept_language` header.
    pub fn choose(chosen: Option<&str>, accept_language: Option<&str>) -> Self {
        let mut wanted: Vec<String> = chosen.map(str::to_owned).into_iter().collect();
        wanted.extend(accept_language.map(preferences).unwrap_or_default());
        for language in wanted {
            if let Some(found) = Self::find(&language) {
                return found;
            }
        }
        Self::find(FALLBACK).expect("US English is always there")
    }

    /// `language` (normalized), else its base language.
    fn find(language: &str) -> Option<Self> {
        let normalized = language.trim().replace('_', "-").to_lowercase();
        let base = normalized.split('-').next().unwrap_or_default().to_owned();
        let all = dictionaries();
        let fallback = all.get(FALLBACK)?;
        for candidate in [normalized, base] {
            if let Some((code, strings)) = all.get_key_value(candidate.as_str()) {
                return Some(Self {
                    code,
                    strings,
                    fallback,
                });
            }
        }
        None
    }

    /// The language code (`de`, `pt-br`), for `<html lang>`.
    pub fn code(&self) -> &'static str {
        self.code
    }

    /// `rtl` for right-to-left languages, else `ltr`.
    pub fn direction(&self) -> &'static str {
        let base = self.code.split('-').next().unwrap_or_default();
        if RIGHT_TO_LEFT.contains(&base) {
            "rtl"
        } else {
            "ltr"
        }
    }

    /// The string `key`.
    pub fn get(&self, key: &'static str) -> &'static str {
        self.strings
            .get(key)
            .or_else(|| self.fallback.get(key))
            .map_or(key, String::as_str)
    }

    /// The string `key` with `{0}` replaced by `value`.
    pub fn format(&self, key: &'static str, value: &str) -> String {
        self.get(key).replace("{0}", value)
    }
}

/// Every language's dictionary, parsed on first use.
fn dictionaries() -> &'static HashMap<&'static str, Dictionary> {
    static PARSED: OnceLock<HashMap<&'static str, Dictionary>> = OnceLock::new();
    PARSED.get_or_init(|| {
        let mut all = HashMap::new();
        for (code, json) in TRANSLATIONS {
            let strings: Dictionary =
                serde_json::from_str(json).expect("generated strings are JSON");
            all.insert(*code, strings);
        }
        all
    })
}

/// `Accept-Language`'s languages, the most wanted first.
fn preferences(header: &str) -> Vec<String> {
    let mut weighted: Vec<Preference> = Vec::new();
    for part in header.split(',') {
        let mut pieces = part.split(';');
        let tag = pieces.next().unwrap_or_default().trim();
        if tag.is_empty() || tag == "*" {
            continue;
        }
        let weight = pieces
            .find_map(|piece| piece.trim().strip_prefix("q="))
            .and_then(|value| value.parse::<f32>().ok())
            .unwrap_or(1.0);
        weighted.push(Preference {
            tag: tag.to_owned(),
            weight,
        });
    }
    weighted.sort_by(|left, right| right.weight.total_cmp(&left.weight));
    weighted
        .into_iter()
        .map(|preference| preference.tag)
        .collect()
}

/// One language of `Accept-Language` and its `q`.
struct Preference {
    tag: String,
    weight: f32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn languages_are_matched_like_jellyfin_web() {
        let german = Translations::choose(None, Some("de-AT,de;q=0.9,en;q=0.5"));
        assert_eq!(german.code(), "de", "the base language");
        assert_eq!(german.get("HeaderLibraries"), "Bibliotheken");
        assert_eq!(german.format("ItemCount", "6"), "6 Einträge");
        let weighted = Translations::choose(None, Some("xx;q=0.2, fr;q=0.8"));
        assert_eq!(weighted.code(), "fr", "by weight");
        let chosen = Translations::choose(Some("pt_BR"), Some("de"));
        assert_eq!(chosen.code(), "pt-br", "the browser's choice first");
        let unknown = Translations::choose(None, Some("xx-YY"));
        assert_eq!(unknown.code(), "en-us");
        assert_eq!(unknown.get("NoSuchKey"), "NoSuchKey", "the key itself");
        assert_eq!(Translations::choose(None, Some("ar")).direction(), "rtl");
        assert_eq!(german.direction(), "ltr");
    }
}
