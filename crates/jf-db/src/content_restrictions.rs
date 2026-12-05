//! `ContentRestrictions`: what a user may see, applied to every item query
//! made for them (Jellyfin `InternalItemsQuery.SetUser` and
//! `LibraryManager.AddUserToQuery`).

use jf_core::ItemId;
use jf_core::PermissionKind;
use jf_core::localization::RatingScore;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::UserDetails;

/// A user's limits on browsable content. The default is a user with
/// access to everything.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ContentRestrictions {
    /// The libraries (CollectionFolder ids) the user may browse; `None`
    /// for all of them.
    pub libraries: Option<Vec<ItemId>>,
    /// Items rated above this are hidden; unrated items are not.
    pub max_parental_rating: Option<RatingScore>,
    /// `UnratedItem` names whose unrated items are hidden.
    pub blocked_unrated: Vec<String>,
    /// Clean tag values (`jf_core::clean_name`): an item with one, or in a
    /// series with one, is hidden.
    pub blocked_tags: Vec<String>,
    /// Clean tag values: when not empty, only items with one, or in a
    /// series with one, are shown.
    pub allowed_tags: Vec<String>,
}

/// How the library restriction applies to a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LibraryScope {
    /// Only items inside the allowed libraries (a query over everything):
    /// Jellyfin keeps items whose `TopParent` is one of the user's views,
    /// which leaves out root folders, the libraries themselves, by-name
    /// items (people, genres) and extras (no parent, so no top parent).
    Inside,
    /// `Inside`, plus by-name items (genres, music genres, studios,
    /// people, years, artists without a library folder): Jellyfin's
    /// `IncludeItemsByName`, used by search.
    InsideOrByName,
    /// Items outside every library (roots, people, genres) pass too: the
    /// query names its parent or its items.
    NotInOthers,
}

impl ContentRestrictions {
    /// The restrictions of `user`: enabled folders unless all are, the
    /// maximum parental rating, blocked unrated kinds (never `Other`, as
    /// Jellyfin), and blocked and allowed tags compared as clean values.
    #[must_use]
    pub fn for_user(user: &UserDetails) -> Self {
        let libraries = if user.has_permission(PermissionKind::EnableAllFolders) {
            None
        } else {
            let mut ids = Vec::new();
            for value in user.preference("EnabledFolders") {
                if let Ok(id) = Uuid::parse_str(value) {
                    ids.push(ItemId::from_uuid(id));
                }
            }
            Some(ids)
        };
        let max_parental_rating = user.max_parental_rating_score.map(|score| RatingScore {
            score,
            sub_score: user.max_parental_rating_sub_score,
        });
        let blocked_unrated = user
            .preference("BlockUnratedItems")
            .iter()
            .filter(|kind| kind.as_str() != "Other")
            .cloned()
            .collect();
        Self {
            libraries,
            max_parental_rating,
            blocked_unrated,
            blocked_tags: clean_tags(user.preference("BlockedTags")),
            allowed_tags: clean_tags(user.preference("AllowedTags")),
        }
    }

    /// Appends ` AND ...` conditions for these restrictions on `items i`.
    pub(crate) fn push_conditions(&self, scope: LibraryScope, sql: &mut QueryBuilder<Postgres>) {
        let ids: Option<Vec<Uuid>> = self
            .libraries
            .as_ref()
            .map(|libraries| libraries.iter().map(|id| id.as_uuid()).collect());
        match (scope, ids) {
            (LibraryScope::Inside, ids) => {
                // `<>` also drops items without a top parent.
                sql.push(" AND i.owner_id IS NULL AND i.top_parent_id <> i.id");
                if let Some(ids) = ids {
                    sql.push(" AND i.top_parent_id = ANY(")
                        .push_bind(ids)
                        .push(")");
                }
            }
            (LibraryScope::InsideOrByName, ids) => {
                sql.push(
                    " AND ((i.kind IN ('Genre', 'MusicGenre', 'Studio', 'Person', 'Year') \
                     OR (i.kind = 'MusicArtist' AND i.parent_id IS NULL)) \
                     OR (i.owner_id IS NULL AND i.top_parent_id <> i.id",
                );
                if let Some(ids) = ids {
                    sql.push(" AND i.top_parent_id = ANY(")
                        .push_bind(ids)
                        .push(")");
                }
                sql.push("))");
            }
            (LibraryScope::NotInOthers, Some(ids)) => {
                sql.push(" AND (i.top_parent_id IS NULL OR i.top_parent_id = ANY(")
                    .push_bind(ids)
                    .push("))");
            }
            (LibraryScope::NotInOthers, None) => {}
        }
        if let Some(max) = self.max_parental_rating {
            push_rating_at_most(max, sql);
        }
        if !self.blocked_unrated.is_empty() {
            sql.push(" AND (i.inherited_parental_rating_value IS NOT NULL OR i.unrated_type IS NULL OR NOT (i.unrated_type = ANY(")
                .push_bind(&self.blocked_unrated)
                .push(")))");
        }
        if !self.blocked_tags.is_empty() {
            sql.push(" AND NOT ");
            push_has_tag_or_series_tag(&self.blocked_tags, sql);
        }
        if !self.allowed_tags.is_empty() {
            sql.push(" AND ");
            push_has_tag_or_series_tag(&self.allowed_tags, sql);
        }
    }
}

/// ` AND` the item's inherited rating is unset or at most `max`.
pub(crate) fn push_rating_at_most(max: RatingScore, sql: &mut QueryBuilder<Postgres>) {
    sql.push(
        " AND (i.inherited_parental_rating_value IS NULL OR i.inherited_parental_rating_value < ",
    )
    .push_bind(max.score)
    .push(" OR (i.inherited_parental_rating_value = ")
    .push_bind(max.score)
    .push(" AND coalesce(i.inherited_parental_rating_sub_value, 0) <= ")
    .push_bind(max.sub_score.unwrap_or(0))
    .push("))");
}

/// ` AND` the item's inherited rating is unset or at least `min`.
pub(crate) fn push_rating_at_least(min: RatingScore, sql: &mut QueryBuilder<Postgres>) {
    sql.push(
        " AND (i.inherited_parental_rating_value IS NULL OR i.inherited_parental_rating_value > ",
    )
    .push_bind(min.score)
    .push(" OR (i.inherited_parental_rating_value = ")
    .push_bind(min.score)
    .push(" AND coalesce(i.inherited_parental_rating_sub_value, 0) >= ")
    .push_bind(min.sub_score.unwrap_or(0))
    .push("))");
}

/// `EXISTS (...)`: the item, or its series, has a tag among `clean_tags`.
fn push_has_tag_or_series_tag(clean_tags: &[String], sql: &mut QueryBuilder<Postgres>) {
    sql.push(
        "EXISTS (SELECT 1 FROM item_value_links l JOIN item_values v ON v.id = l.value_id \
         WHERE (l.item_id = i.id OR l.item_id = i.series_id) AND v.kind = 'Tag' AND v.clean_value = ANY(",
    )
    .push_bind(clean_tags)
    .push("))");
}

/// Non-blank tags as clean values (Jellyfin `RemoveDiacritics` and
/// `ToLowerInvariant`).
fn clean_tags(tags: &[String]) -> Vec<String> {
    tags.iter()
        .filter(|tag| !tag.trim().is_empty())
        .map(|tag| jf_core::clean_name(tag))
        .collect()
}
