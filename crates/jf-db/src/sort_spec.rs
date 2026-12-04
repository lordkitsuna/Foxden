//! `SortSpec`: item query sort keys and the `ORDER BY` they produce.

use sqlx::Postgres;
use sqlx::QueryBuilder;

use crate::ItemQuery;
use crate::name_filters;

/// A sort key (Jellyfin `ItemSortBy`, the supported subset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemSortField {
    SortName,
    Name,
    SeriesSortName,
    DateCreated,
    DateLastContentAdded,
    PremiereDate,
    StartDate,
    ProductionYear,
    CommunityRating,
    CriticRating,
    OfficialRating,
    Runtime,
    IndexNumber,
    ParentIndexNumber,
    IsFolder,
    Random,
    /// Per user (needs `ItemQuery::user_id`).
    DatePlayed,
    /// Per user.
    PlayCount,
    /// Per user.
    IsPlayed,
    /// Per user.
    IsFavoriteOrLiked,
}

impl ItemSortField {
    /// Whether the key reads the user's data.
    #[must_use]
    pub const fn is_per_user(self) -> bool {
        matches!(
            self,
            Self::DatePlayed | Self::PlayCount | Self::IsPlayed | Self::IsFavoriteOrLiked
        )
    }
}

/// Sort direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SortDirection {
    #[default]
    Ascending,
    Descending,
}

/// One sort key and its direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SortSpec {
    pub field: ItemSortField,
    pub direction: SortDirection,
}

/// `ORDER BY` as Jellyfin's `ApplyOrder`: when searching, match quality
/// first (exact, prefix + space, prefix, contains) and sort name next; a
/// leading sort-name key is followed by the name; NULLs first ascending
/// and last descending (SQLite's order); the id last.
pub(crate) fn push_order(query: &ItemQuery, user_data: bool, sql: &mut QueryBuilder<Postgres>) {
    sql.push(" ORDER BY ");
    let cleaned = name_filters::cleaned_search_term(query);
    if let Some(term) = &cleaned {
        let escaped = name_filters::escape_like(term);
        sql.push("CASE WHEN i.clean_name = ")
            .push_bind(term)
            .push(" THEN 0 WHEN i.clean_name LIKE ")
            .push_bind(format!("{escaped} %"))
            .push(" THEN 1 WHEN i.clean_name LIKE ")
            .push_bind(format!("{escaped}%"))
            .push(" THEN 2 ELSE 3 END, ");
    }
    let sort_name = SortSpec {
        field: ItemSortField::SortName,
        direction: SortDirection::Ascending,
    };
    let mut sort = Vec::with_capacity(query.sort.len() + 1);
    if cleaned.is_some() || query.sort.is_empty() {
        sort.push(sort_name);
    }
    sort.extend_from_slice(&query.sort);
    for (index, spec) in sort.iter().enumerate() {
        let Some(expression) = sort_expression(spec.field, user_data) else {
            continue;
        };
        let direction = match spec.direction {
            SortDirection::Ascending => " ASC NULLS FIRST, ",
            SortDirection::Descending => " DESC NULLS LAST, ",
        };
        sql.push(expression).push(direction);
        if index == 0 && spec.field == ItemSortField::SortName {
            sql.push("i.name").push(direction);
        }
    }
    sql.push("i.id");
}

/// The SQL for a sort key; `None` for a per-user key without user data.
const fn sort_expression(field: ItemSortField, user_data: bool) -> Option<&'static str> {
    if field.is_per_user() && !user_data {
        return None;
    }
    let expression = match field {
        ItemSortField::SortName => "i.sort_name",
        ItemSortField::Name => "i.clean_name",
        ItemSortField::SeriesSortName => "series.name",
        ItemSortField::DateCreated => "i.date_created",
        ItemSortField::DateLastContentAdded => "i.date_last_media_added",
        ItemSortField::PremiereDate => "i.premiere_date",
        ItemSortField::StartDate => "i.start_date",
        ItemSortField::ProductionYear => "i.production_year",
        ItemSortField::CommunityRating => "i.community_rating",
        ItemSortField::CriticRating => "i.critic_rating",
        ItemSortField::OfficialRating => "i.official_rating",
        ItemSortField::Runtime => "i.run_time_ticks",
        ItemSortField::IndexNumber => "i.index_number",
        ItemSortField::ParentIndexNumber => "i.parent_index_number",
        ItemSortField::IsFolder => "i.is_folder",
        ItemSortField::Random => "random()",
        ItemSortField::DatePlayed => "ud.last_played_date",
        ItemSortField::PlayCount => "coalesce(ud.play_count, 0)",
        ItemSortField::IsPlayed => "coalesce(ud.played, false)",
        ItemSortField::IsFavoriteOrLiked => {
            "(coalesce(ud.is_favorite, false) OR coalesce(ud.rating >= 6.5, false))"
        }
    };
    Some(expression)
}
