//! `PresenceFilters`: item queries by whether an item has an overview,
//! provider ids or extras.

use sqlx::Postgres;
use sqlx::QueryBuilder;

/// Extra types Jellyfin counts as special features (`DisplayExtraTypes`).
const SPECIAL_FEATURE_TYPES: [&str; 9] = [
    "Unknown",
    "BehindTheScenes",
    "Clip",
    "DeletedScene",
    "Interview",
    "Sample",
    "Scene",
    "Featurette",
    "Short",
];

/// Whether an item has something. Each `Some(false)` asks for items
/// without it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PresenceFilters {
    /// A non-empty overview.
    pub has_overview: Option<bool>,
    pub has_imdb_id: Option<bool>,
    pub has_tmdb_id: Option<bool>,
    pub has_tvdb_id: Option<bool>,
    /// Any provider id at all (our unmatched-items report).
    pub has_any_provider_id: Option<bool>,
    /// A local trailer or a remote one (ADR 0015: Jellyfin tests for any
    /// extra).
    pub has_trailer: Option<bool>,
    /// An extra of a special feature type (ADR 0015).
    pub has_special_feature: Option<bool>,
    /// A theme song extra (ADR 0015).
    pub has_theme_song: Option<bool>,
    /// A theme video extra (ADR 0015).
    pub has_theme_video: Option<bool>,
}

impl PresenceFilters {
    /// Appends ` AND ...` conditions on `items i`.
    pub(crate) fn push_conditions(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(has) = self.has_overview {
            sql.push(" AND (coalesce(i.overview, '') <> '') = ")
                .push_bind(has);
        }
        for (provider, has) in [
            ("imdb", self.has_imdb_id),
            ("tmdb", self.has_tmdb_id),
            ("tvdb", self.has_tvdb_id),
        ] {
            if let Some(has) = has {
                sql.push(" AND EXISTS (SELECT 1 FROM item_provider_ids p WHERE p.item_id = i.id AND lower(p.provider) = ")
                    .push_bind(provider)
                    .push(") = ")
                    .push_bind(has);
            }
        }
        if let Some(has) = self.has_any_provider_id {
            sql.push(" AND EXISTS (SELECT 1 FROM item_provider_ids p WHERE p.item_id = i.id) = ")
                .push_bind(has);
        }
        if let Some(has) = self.has_trailer {
            sql.push(" AND (EXISTS (SELECT 1 FROM items e WHERE e.owner_id = i.id AND e.extra_type = 'Trailer') \
                 OR coalesce(i.data -> 'RemoteTrailers' <> '[]'::jsonb, false)) = ")
                .push_bind(has);
        }
        let extras: [(&[&str], Option<bool>); 3] = [
            (&SPECIAL_FEATURE_TYPES, self.has_special_feature),
            (&["ThemeSong"], self.has_theme_song),
            (&["ThemeVideo"], self.has_theme_video),
        ];
        for (types, has) in extras {
            if let Some(has) = has {
                sql.push(" AND EXISTS (SELECT 1 FROM items e WHERE e.owner_id = i.id AND e.extra_type = ANY(")
                    .push_bind(types)
                    .push(")) = ")
                    .push_bind(has);
            }
        }
    }
}
