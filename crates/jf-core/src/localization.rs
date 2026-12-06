//! Jellyfin's localization data (`Emby.Server.Implementations/Localization`,
//! copied into `data/localization` by `scripts/import-localization.py`):
//! cultures, countries, rating systems, UI languages and the server's
//! strings, parsed as `LocalizationManager` does.

use std::collections::HashMap;
use std::sync::LazyLock;

use serde_json::Value;

use crate::ordinal_ignore_case;

/// `countries.json` (a `CountryInfo` list).
pub const COUNTRIES_JSON: &str = include_str!("../data/localization/countries.json");
/// `GetLocalizationOptions` as a `LocalizationOption` list.
pub const LOCALIZATION_OPTIONS_JSON: &str = include_str!("../data/localization/options.json");
const ISO_639_2: &str = include_str!("../data/localization/iso6392.txt");
const RATINGS_JSON: &str = include_str!("../data/localization/ratings.json");
const STRINGS_JSON: &str = include_str!("../data/localization/strings.json");
/// `LocalizationManager.DefaultCulture`.
const DEFAULT_CULTURE: &str = "en-US";

/// A language (`CultureDto`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Culture {
    /// The English name, or the alpha-2 code when that contains `-`.
    pub name: String,
    pub display_name: String,
    pub two_letter_name: String,
    /// ISO 639-2/T first, then 639-2/B when it differs.
    pub three_letter_names: Vec<String>,
}

/// A rating's score (`ParentalRatingScore`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RatingScore {
    pub score: i32,
    pub sub_score: Option<i32>,
}

/// One country's ratings: each rating string with its score, in the order
/// a .NET `Dictionary` keeps them (first insertion wins the position, the
/// last assignment the value; keys case-sensitive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RatingSystem {
    pub country_code: String,
    pub ratings: Vec<(String, Option<RatingScore>)>,
}

/// `LoadCultures`: every `iso6392.txt` line with an English name and an
/// alpha-2 code, in file order.
///
/// # Panics
/// Never: the embedded file is checked by the tests.
#[must_use]
pub fn cultures() -> &'static [Culture] {
    static CULTURES: LazyLock<Vec<Culture>> = LazyLock::new(|| {
        ISO_639_2
            .trim_start_matches('\u{feff}')
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| {
                let parts: Vec<&str> = line.split('|').collect();
                assert_eq!(parts.len(), 5, "invalid culture line {line:?}");
                let display_name = parts[3];
                let two_letter = parts[2];
                if display_name.trim().is_empty() || two_letter.trim().is_empty() {
                    return None;
                }
                let name = if two_letter.contains('-') {
                    two_letter
                } else {
                    display_name
                };
                let mut three_letter_names = vec![parts[0].to_owned()];
                if !parts[1].trim().is_empty() {
                    three_letter_names.push(parts[1].to_owned());
                }
                Some(Culture {
                    name: name.to_owned(),
                    display_name: display_name.to_owned(),
                    two_letter_name: two_letter.to_owned(),
                    three_letter_names,
                })
            })
            .collect()
    });
    &CULTURES
}

/// The rating systems, keyed by country code.
///
/// # Panics
/// Never: the embedded file is checked by the tests.
#[must_use]
pub fn rating_systems() -> &'static [RatingSystem] {
    static SYSTEMS: LazyLock<Vec<RatingSystem>> = LazyLock::new(|| {
        let systems: Vec<Value> =
            serde_json::from_str(RATINGS_JSON).expect("ratings.json is valid JSON");
        systems.iter().filter_map(parse_rating_system).collect()
    });
    &SYSTEMS
}

/// The rating system of `country_code` (ignoring case, as Jellyfin's
/// dictionary of systems); of two files for one country (`gb`), the last
/// one loaded, which replaces the first in that dictionary.
#[must_use]
pub fn rating_system(country_code: &str) -> Option<&'static RatingSystem> {
    rating_systems()
        .iter()
        .rfind(|system| system.country_code.eq_ignore_ascii_case(country_code))
}

/// Jellyfin's `FindLanguageInfo`: the first culture whose display name,
/// name, ISO 639-2 code or two-letter code is `language`, ignoring case.
#[must_use]
pub fn find_language(language: &str) -> Option<&'static Culture> {
    if language.is_empty() {
        return None;
    }
    cultures().iter().find(|culture| {
        ordinal_ignore_case::eq(language, &culture.display_name)
            || ordinal_ignore_case::eq(language, &culture.name)
            || culture
                .three_letter_names
                .iter()
                .any(|name| ordinal_ignore_case::eq(language, name))
            || ordinal_ignore_case::eq(language, &culture.two_letter_name)
    })
}

/// `TryGetISO6392TFromB`: the ISO 639-2/T code of a 639-2/B code (`ger`
/// → `deu`), ignoring case.
#[must_use]
pub fn iso_639_2_t_from_b(code: &str) -> Option<&'static str> {
    cultures()
        .iter()
        .find(|culture| {
            culture
                .three_letter_names
                .get(1)
                .is_some_and(|b| ordinal_ignore_case::eq(b, code))
        })
        .map(|culture| culture.three_letter_names[0].as_str())
}

/// The server's string tables (`Core/*.json`), by resource name.
fn string_tables() -> &'static HashMap<String, HashMap<String, String>> {
    static TABLES: LazyLock<HashMap<String, HashMap<String, String>>> =
        LazyLock::new(|| serde_json::from_str(STRINGS_JSON).unwrap_or_default());
    &TABLES
}

/// `GetLocalizedString(phrase, culture)`: the culture's text, else
/// en-US's, else the phrase itself. Phrases match ignoring case; an empty
/// culture is en-US.
#[must_use]
pub fn localized_string(phrase: &str, culture: &str) -> String {
    let culture = if culture.is_empty() {
        DEFAULT_CULTURE
    } else {
        culture
    };
    let lookup = |table: &str| {
        let table = string_tables().get(table)?;
        table.get(phrase).or_else(|| {
            table
                .iter()
                .find(|(key, _)| ordinal_ignore_case::eq(key, phrase))
                .map(|(_, value)| value)
        })
    };
    lookup(&resource_name(culture))
        .or_else(|| lookup(DEFAULT_CULTURE))
        .map_or_else(|| phrase.to_owned(), Clone::clone)
}

/// `GetResourceFilename` without `.json`: `pt-br` → `pt-BR`, `FR` → `fr`.
fn resource_name(culture: &str) -> String {
    match culture.split_once('-') {
        Some((language, region)) if !region.contains('-') => {
            format!("{}-{}", language.to_lowercase(), region.to_uppercase())
        }
        _ => culture.to_lowercase(),
    }
}

/// One system from JSON; systems without a `ratings` list are skipped, as
/// `LoadAll` does.
fn parse_rating_system(value: &Value) -> Option<RatingSystem> {
    let country_code = value.get("countryCode")?.as_str()?.to_owned();
    let mut ratings: Vec<(String, Option<RatingScore>)> = Vec::new();
    for entry in value.get("ratings")?.as_array()? {
        let score = entry.get("ratingScore").and_then(|score| {
            Some(RatingScore {
                score: i32::try_from(score.get("score")?.as_i64()?).ok()?,
                sub_score: score
                    .get("subScore")
                    .and_then(Value::as_i64)
                    .and_then(|sub| i32::try_from(sub).ok()),
            })
        });
        for name in entry
            .get("ratingStrings")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(name) = name.as_str() else { continue };
            match ratings.iter_mut().find(|(existing, _)| existing == name) {
                Some(existing) => existing.1 = score,
                None => ratings.push((name.to_owned(), score)),
            }
        }
    }
    Some(RatingSystem {
        country_code,
        ratings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings() {
        assert_eq!(localized_string("HearingImpaired", ""), "Hearing Impaired");
        assert_eq!(
            localized_string("hearingimpaired", "en-US"),
            "Hearing Impaired"
        );
        assert_eq!(localized_string("Forced", "DE"), "Erzwungen");
        assert_eq!(
            localized_string("Default", "pt-br"),
            localized_string("Default", "pt-BR")
        );
        assert_eq!(
            localized_string("Forced", "xx-YY"),
            "Forced",
            "en-US for unknown cultures"
        );
        assert_eq!(localized_string("NoSuchPhrase", "de"), "NoSuchPhrase");
        assert_eq!(resource_name("zh-hant-tw"), "zh-hant-tw");
        assert_eq!(iso_639_2_t_from_b("GER"), Some("deu"));
        assert_eq!(iso_639_2_t_from_b("deu"), None, "already T");
        assert_eq!(iso_639_2_t_from_b("eng"), None, "one code");
    }

    #[test]
    fn cultures_parse_like_jellyfin() {
        let cultures = cultures();
        let english = cultures
            .iter()
            .find(|culture| culture.two_letter_name == "en")
            .unwrap();
        assert_eq!(english.name, "English");
        assert_eq!(english.three_letter_names, ["eng"]);
        let french = cultures
            .iter()
            .find(|culture| culture.two_letter_name == "fr")
            .unwrap();
        assert_eq!(french.three_letter_names, ["fra", "fre"], "639-2/T first");
        let canadian = cultures
            .iter()
            .find(|culture| culture.two_letter_name == "fr-ca")
            .unwrap();
        assert_eq!(canadian.name, "fr-ca", "a dashed code is the name");
        assert_eq!(canadian.display_name, "French (Canada)");
        assert!(
            cultures
                .iter()
                .all(|culture| !culture.two_letter_name.is_empty())
        );
    }

    #[test]
    fn rating_systems_load() {
        assert_eq!(rating_systems().len(), 45);
        let us = rating_system("US").unwrap();
        let (name, score) = &us.ratings[0];
        assert_eq!(name, "Approved");
        assert_eq!(
            *score,
            Some(RatingScore {
                score: 0,
                sub_score: Some(0)
            })
        );
        assert!(us.ratings.iter().any(|(name, _)| name == "PG-13"));
    }

    #[test]
    fn find_language_matches_any_name() {
        for name in ["de", "deu", "ger", "german", "GERMAN"] {
            let culture = find_language(name).expect("German");
            assert_eq!(culture.two_letter_name, "de", "{name}");
        }
        assert!(find_language("").is_none(), "empty");
        assert!(find_language("klingon").is_none(), "unknown");
    }

    #[test]
    fn embedded_json_parses() {
        let countries: Vec<Value> = serde_json::from_str(COUNTRIES_JSON).unwrap();
        assert!(countries.len() > 100);
        let options: Vec<Value> = serde_json::from_str(LOCALIZATION_OPTIONS_JSON).unwrap();
        assert_eq!(options.len(), 71);
    }
}
