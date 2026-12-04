//! Parental rating scores (`LocalizationManager.GetRatingScore`) and the
//! unrated kind of an item (`BaseItem.GetBlockUnratedType`).

use crate::ItemKind;
use crate::dotnet_text;
use crate::localization;
use crate::localization::RatingScore;
use crate::localization::RatingSystem;
use crate::ordinal_ignore_case;

/// Ratings that mean "not rated" (compared ignoring case).
const UNRATED_VALUES: [&str; 4] = ["n/a", "unrated", "not rated", "nr"];

/// Prefixes removed before a lookup ("Rated R"), in Jellyfin's order.
const RATED_PREFIXES: [&str; 3] = ["Rated :", "Rated:", "Rated "];

/// Jellyfin's `GetRatingScore`: the score of `rating` in the rating system
/// of `country_code` (when given) or `server_country` (the server's
/// `MetadataCountryCode`), then the US system, then every system; a
/// "Country: rating" takes the part after the last `:`, a "DE-18" the part
/// after the last `-` in the system of the language before the first `-`.
/// `None` for unrated, unknown or empty ratings.
#[must_use]
pub fn score(
    rating: &str,
    country_code: Option<&str>,
    server_country: &str,
) -> Option<RatingScore> {
    if rating.is_empty()
        || UNRATED_VALUES
            .iter()
            .any(|unrated| ordinal_ignore_case::eq(rating, unrated))
    {
        return None;
    }
    if let Some(age) = dotnet_text::parse_int(rating) {
        return Some(RatingScore {
            score: age,
            sub_score: None,
        });
    }
    let mut rating = rating.to_owned();
    for prefix in RATED_PREFIXES {
        rating = ordinal_ignore_case::replace(&rating, prefix, "");
    }
    let rating = rating.trim();
    let country = country_code
        .filter(|code| !code.is_empty())
        .unwrap_or(server_country);
    let systems = [
        localization::rating_system(country),
        localization::rating_system("us"),
    ];
    for system in systems.into_iter().flatten() {
        if let Some(found) = lookup(system, rating) {
            return found;
        }
    }
    for system in systems_in_lookup_order() {
        if let Some(found) = lookup(system, rating) {
            return found;
        }
    }
    split_score(rating, server_country)
}

/// The score after a `:` or a country prefix, when the rating has one.
fn split_score(rating: &str, server_country: &str) -> Option<RatingScore> {
    if let Some(colon) = rating.rfind(':') {
        let right = &rating[colon + 1..];
        // An empty right part falls through to the `-` rule, as Jellyfin.
        if !right.is_empty() {
            return score(right, None, server_country);
        }
    }
    let dash = rating.rfind('-')?;
    let right = &rating[dash + 1..];
    if right.is_empty() {
        return None;
    }
    let left = &rating[..rating.find('-').unwrap_or(dash)];
    let language =
        localization::find_language(left).map(|culture| culture.two_letter_name.as_str());
    score(right, language, server_country)
}

/// The rating's entry in `system` (case-sensitive, as Jellyfin's
/// dictionaries): `Some(score)` when listed, even without a score.
fn lookup(system: &RatingSystem, rating: &str) -> Option<Option<RatingScore>> {
    system
        .ratings
        .iter()
        .find(|(name, _)| name == rating)
        .map(|(_, score)| *score)
}

/// Every rating system once, in the order Jellyfin's dictionary of systems
/// enumerates them: a country's first position, its last system.
fn systems_in_lookup_order() -> impl Iterator<Item = &'static RatingSystem> {
    let systems = localization::rating_systems();
    systems
        .iter()
        .enumerate()
        .filter_map(move |(index, system)| {
            let earlier = systems[..index].iter().any(|other| {
                other
                    .country_code
                    .eq_ignore_ascii_case(&system.country_code)
            });
            if earlier {
                None
            } else {
                localization::rating_system(&system.country_code)
            }
        })
}

/// The `UnratedItem` name an unrated item of `kind` is blocked under
/// (`GetBlockUnratedType`, for library items).
#[must_use]
pub const fn unrated_kind(kind: ItemKind) -> &'static str {
    match kind {
        ItemKind::Movie | ItemKind::BoxSet => "Movie",
        ItemKind::Series | ItemKind::Season | ItemKind::Episode => "Series",
        ItemKind::Book | ItemKind::AudioBook => "Book",
        ItemKind::Audio | ItemKind::MusicAlbum | ItemKind::MusicArtist | ItemKind::MusicVideo => {
            "Music"
        }
        ItemKind::Trailer => "Trailer",
        ItemKind::LiveTvChannel => "LiveTvChannel",
        ItemKind::LiveTvProgram => "LiveTvProgram",
        _ => "Other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rated(score: i32, sub_score: Option<i32>) -> Option<RatingScore> {
        Some(RatingScore { score, sub_score })
    }

    /// `GetRatingLevel_GivenValidString_Success` (the server country is the
    /// configured `MetadataCountryCode`).
    #[test]
    fn get_rating_level_given_valid_string_success() {
        let cases = [
            ("CA-R", "CA", rated(18, Some(1))),
            ("FSK-16", "DE", rated(16, None)),
            ("FSK-18", "DE", rated(18, None)),
            ("FSK-18", "US", rated(18, None)),
            ("TV-MA", "US", rated(17, Some(1))),
            ("XXX", "asdf", rated(1000, None)),
            ("Germany: FSK-18", "DE", rated(18, None)),
            ("Rated : R", "US", rated(17, Some(0))),
            ("Rated: R", "US", rated(17, Some(0))),
            ("Rated R", "US", rated(17, Some(0))),
            (" PG-13 ", "US", rated(13, Some(0))),
        ];
        for (rating, country, expected) in cases {
            assert_eq!(
                score(rating, None, country),
                expected,
                "{rating} in {country}"
            );
        }
    }

    /// `GetRatingLevel_GivenValidAge_Success`.
    #[test]
    fn get_rating_level_given_valid_age_success() {
        for age in [0, 1, 6, 12, 42, 9999] {
            assert_eq!(score(&age.to_string(), None, "nl"), rated(age, None));
        }
    }

    /// `GetRatingLevel_GivenUnratedString_Success`.
    #[test]
    fn get_rating_level_given_unrated_string_success() {
        for rating in ["NR", "unrated", "Not Rated", "n/a", ""] {
            assert_eq!(score(rating, None, "US"), None, "{rating}");
        }
    }

    /// `GetRatingLevel_Split_Success`.
    #[test]
    fn get_rating_level_split_success() {
        for rating in ["-NO RATING SHOWN-", ":NO RATING SHOWN:"] {
            assert_eq!(score(rating, None, "US"), None, "{rating}");
        }
    }

    /// `GetRatingScore_FallbackPrioritizesUS_Success`.
    #[test]
    fn get_rating_score_fallback_prioritizes_us_success() {
        let cases = [
            ("TV-MA", "DE", rated(17, Some(1))),
            ("PG-13", "FR", rated(13, Some(0))),
            ("R", "JP", rated(17, Some(0))),
        ];
        for (rating, country, expected) in cases {
            assert_eq!(
                score(rating, None, country),
                expected,
                "{rating} in {country}"
            );
        }
    }

    #[test]
    fn a_given_country_beats_the_server_country() {
        assert_eq!(score("FSK-16", Some("de"), "US"), rated(16, None));
        assert_eq!(score("12", Some("de"), "US"), rated(12, None));
    }

    #[test]
    fn lookups_follow_jellyfins_dictionaries() {
        // An empty country means the server's: Australia's "M", not the
        // first system's.
        assert_eq!(score("M", Some(""), "au"), rated(15, Some(2)));
        // Ratings match case-sensitively; "pg-13" falls to the "-" rule.
        assert_eq!(score("pg-13", None, "US"), rated(13, None));
        // The language is the part before the first "-": Catalan's "ca"
        // picks Canada's system.
        assert_eq!(score("ca-x-R", None, "US"), rated(18, Some(1)));
    }

    #[test]
    fn unrated_kinds() {
        assert_eq!(unrated_kind(ItemKind::Episode), "Series");
        assert_eq!(unrated_kind(ItemKind::MusicAlbum), "Music");
        assert_eq!(unrated_kind(ItemKind::CollectionFolder), "Other");
    }
}
