//! `RatingFilters`: item queries by community, critic, official and
//! parental rating.

use foxden_core::localization::RatingScore;
use sqlx::Postgres;
use sqlx::QueryBuilder;

use crate::content_restrictions;

/// Rating filters a request asks for (the user's own limit is in
/// `ContentRestrictions` and always applies, ADR 0015).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RatingFilters {
    pub min_community_rating: Option<f64>,
    pub min_critic_rating: Option<f64>,
    /// Official rating strings, matched exactly.
    pub official_ratings: Vec<String>,
    /// Has a non-empty official rating.
    pub has_official_rating: Option<bool>,
    /// Has an inherited parental rating score.
    pub has_parental_rating: Option<bool>,
    /// Unrated items pass, as in Jellyfin.
    pub min_parental_rating: Option<RatingScore>,
    /// Unrated items pass, as in Jellyfin.
    pub max_parental_rating: Option<RatingScore>,
}

impl RatingFilters {
    /// Appends ` AND ...` conditions on `items i`.
    pub(crate) fn push_conditions(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(min) = self.min_community_rating {
            sql.push(" AND i.community_rating >= ").push_bind(min);
        }
        if let Some(min) = self.min_critic_rating {
            sql.push(" AND i.critic_rating >= ").push_bind(min);
        }
        if !self.official_ratings.is_empty() {
            sql.push(" AND i.official_rating = ANY(")
                .push_bind(&self.official_ratings)
                .push(")");
        }
        if let Some(has) = self.has_official_rating {
            sql.push(" AND (coalesce(i.official_rating, '') <> '') = ")
                .push_bind(has);
        }
        if let Some(has) = self.has_parental_rating {
            sql.push(" AND (i.inherited_parental_rating_value IS NOT NULL) = ")
                .push_bind(has);
        }
        if let Some(min) = self.min_parental_rating {
            content_restrictions::push_rating_at_least(min, sql);
        }
        if let Some(max) = self.max_parental_rating {
            content_restrictions::push_rating_at_most(max, sql);
        }
    }
}
