//! `LocalizationController` (`Jellyfin.Api/Controllers/LocalizationController.cs`,
//! `[Authorize(Policy = FirstTimeSetupOrDefault)]`) over Jellyfin's data
//! (`foxden_core::localization`).

use std::collections::HashSet;

use axum::extract::State;
use axum::http::Method;
use axum::response::Response;
use axum::routing;
use foxden_core::localization;
use foxden_core::localization::RatingScore;
use foxden_model::generated::objects::CountryInfo;
use foxden_model::generated::objects::CultureDto;
use foxden_model::generated::objects::LocalizationOption;
use foxden_model::generated::objects::ParentalRating;
use foxden_model::generated::objects::ParentalRatingScore;

use crate::ApiError;
use crate::ApiRoute;
use crate::AppState;
use crate::Authorized;
use crate::FirstTimeSetupOrDefault;
use crate::Negotiation;

/// The Localization routes.
pub const LOCALIZATION_ROUTES: &[ApiRoute] = &[
    ApiRoute {
        method: Method::GET,
        path: "/Localization/Cultures",
        endpoint: |filter| routing::on(filter, cultures),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Localization/Countries",
        endpoint: |filter| routing::on(filter, countries),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Localization/ParentalRatings",
        endpoint: |filter| routing::on(filter, parental_ratings),
    },
    ApiRoute {
        method: Method::GET,
        path: "/Localization/Options",
        endpoint: |filter| routing::on(filter, options),
    },
];

/// `GET /Localization/Cultures`: one culture per display name (ignoring
/// case, first wins), ordered by display name. Ordinal order equals ICU's
/// for this data (a test pins it).
async fn cultures(
    _: Authorized<FirstTimeSetupOrDefault>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    negotiation.json(&culture_list())
}

/// `GET /Localization/Countries`: `countries.json` as `CountryInfo`s.
async fn countries(
    _: Authorized<FirstTimeSetupOrDefault>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let countries: Vec<CountryInfo> = serde_json::from_str(localization::COUNTRIES_JSON)
        .map_err(|error| ApiError::Internal(format!("countries.json: {error}")))?;
    negotiation.json(&countries)
}

/// `GET /Localization/ParentalRatings`: the ratings of the server's
/// `MetadataCountryCode` plus Jellyfin's common ones.
async fn parental_ratings(
    _: Authorized<FirstTimeSetupOrDefault>,
    State(state): State<AppState>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let country = state.config.server().metadata_country_code.clone();
    negotiation.json(&parental_rating_list(&country))
}

/// `GET /Localization/Options`: the UI languages.
async fn options(
    _: Authorized<FirstTimeSetupOrDefault>,
    negotiation: Negotiation,
) -> Result<Response, ApiError> {
    let options: Vec<LocalizationOption> =
        serde_json::from_str(localization::LOCALIZATION_OPTIONS_JSON)
            .map_err(|error| ApiError::Internal(format!("options.json: {error}")))?;
    negotiation.json(&options)
}

/// `GetCultures().DistinctBy(DisplayName, OrdinalIgnoreCase).OrderBy(DisplayName)`.
#[must_use]
pub fn culture_list() -> Vec<CultureDto> {
    let mut seen = HashSet::new();
    let mut cultures: Vec<CultureDto> = localization::cultures()
        .iter()
        .filter(|culture| seen.insert(culture.display_name.to_uppercase()))
        .map(|culture| CultureDto {
            display_name: culture.display_name.clone(),
            name: culture.name.clone(),
            three_letter_iso_language_name: culture.three_letter_names.first().cloned(),
            three_letter_iso_language_names: culture.three_letter_names.clone(),
            two_letter_iso_language_name: culture.two_letter_name.clone(),
        })
        .collect();
    cultures.sort_by(|left, right| left.display_name.cmp(&right.display_name));
    cultures
}

/// `LocalizationManager.GetParentalRatings`: the country's ratings (none for
/// an unknown country), then "Unrated" (always: Jellyfin's check tests the
/// items, never null, instead of their scores) and each common score that is
/// missing (Approved 0, 10, 13, 14, 21 unless some score is at least 21,
/// XXX 1000, Banned 1001); a stable sort by score then sub-score, missing
/// values first.
#[must_use]
pub fn parental_rating_list(country_code: &str) -> Vec<ParentalRating> {
    let mut ratings: Vec<(String, Option<RatingScore>)> = localization::rating_system(country_code)
        .map(|system| system.ratings.clone())
        .unwrap_or_default();
    ratings.push(("Unrated".to_owned(), None));
    let has_score = |ratings: &[(String, Option<RatingScore>)], score: i32| {
        ratings
            .iter()
            .any(|(_, rating)| rating.is_some_and(|rating| rating.score == score))
    };
    for (name, score) in [("Approved", 0), ("10", 10), ("13", 13), ("14", 14)] {
        if !has_score(&ratings, score) {
            ratings.push((
                name.to_owned(),
                Some(RatingScore {
                    score,
                    sub_score: None,
                }),
            ));
        }
    }
    if !ratings
        .iter()
        .any(|(_, rating)| rating.is_some_and(|rating| rating.score >= 21))
    {
        ratings.push((
            "21".to_owned(),
            Some(RatingScore {
                score: 21,
                sub_score: None,
            }),
        ));
    }
    for (name, score) in [("XXX", 1000), ("Banned", 1001)] {
        if !has_score(&ratings, score) {
            ratings.push((
                name.to_owned(),
                Some(RatingScore {
                    score,
                    sub_score: None,
                }),
            ));
        }
    }
    ratings.sort_by_key(|(_, rating)| {
        (
            rating.map(|rating| rating.score),
            rating.and_then(|rating| rating.sub_score),
        )
    });
    ratings
        .into_iter()
        .map(|(name, score)| ParentalRating {
            name,
            rating_score: score.map(|score| ParentalRatingScore {
                score: score.score,
                sub_score: score.sub_score,
            }),
            value: score.map(|score| score.score),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cultures_are_distinct_and_sorted() {
        let cultures = culture_list();
        assert_eq!(cultures.len(), 192);
        assert!(
            cultures
                .windows(2)
                .all(|pair| pair[0].display_name < pair[1].display_name)
        );
        let english = cultures
            .iter()
            .find(|culture| culture.name == "English")
            .unwrap();
        assert_eq!(
            english.three_letter_iso_language_name.as_deref(),
            Some("eng")
        );
    }

    #[test]
    fn ordinal_and_linguistic_order_agree() {
        // Jellyfin sorts with the current culture (ICU); for these names the
        // ordinal order is the same: no case or accent decides an order.
        let cultures = culture_list();
        let mut folded: Vec<String> = cultures
            .iter()
            .map(|culture| culture.display_name.to_lowercase())
            .collect();
        let before = folded.clone();
        folded.sort();
        assert_eq!(folded, before);
    }

    #[test]
    fn us_ratings_with_common_additions() {
        let ratings = parental_rating_list("us");
        assert_eq!(ratings[0].name, "Unrated");
        assert_eq!(ratings[0].value, None);
        assert_eq!(ratings[1].name, "Approved");
        assert!(ratings.iter().any(|rating| rating.name == "PG-13"));
        assert!(
            ratings
                .iter()
                .any(|rating| rating.name == "XXX" || rating.value == Some(1000))
        );
        let scores: Vec<Option<i32>> = ratings.iter().map(|rating| rating.value).collect();
        let mut sorted = scores.clone();
        sorted.sort();
        assert_eq!(scores, sorted);
    }

    #[test]
    fn unknown_country_gets_only_the_common_ratings() {
        let names: Vec<String> = parental_rating_list("zz")
            .into_iter()
            .map(|rating| rating.name)
            .collect();
        assert_eq!(
            names,
            [
                "Unrated", "Approved", "10", "13", "14", "21", "XXX", "Banned"
            ]
        );
    }
}
