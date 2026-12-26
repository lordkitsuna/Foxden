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
    /// A track's album name.
    Album,
    /// The first artist (clean value).
    Artist,
    /// The first album artist (clean value).
    AlbumArtist,
    /// The first studio (clean value).
    Studio,
    /// The file's total bitrate.
    VideoBitRate,
    /// Per user (needs `ItemQuery::user_id`).
    DatePlayed,
    /// Per user.
    PlayCount,
    /// Per user.
    IsPlayed,
    /// Per user.
    IsUnplayed,
    /// Per user.
    IsFavoriteOrLiked,
}

impl ItemSortField {
    /// Whether the key reads the user's data.
    #[must_use]
    pub const fn is_per_user(self) -> bool {
        matches!(
            self,
            Self::DatePlayed
                | Self::PlayCount
                | Self::IsPlayed
                | Self::IsUnplayed
                | Self::IsFavoriteOrLiked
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
/// and last descending (SQLite's order); the id last. Keys that are never
/// NULL get the plain direction: PostgreSQL matches an index's order only
/// with the same NULLS placement, whatever the column's constraint, and
/// the default-order indexes (`items_kind_sort_name`,
/// `items_kind_date_created`) put NULLs the other way.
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
        let direction = match (spec.direction, is_never_null(spec.field)) {
            (SortDirection::Ascending, false) => " ASC NULLS FIRST, ",
            (SortDirection::Descending, false) => " DESC NULLS LAST, ",
            (SortDirection::Ascending, true) => " ASC, ",
            (SortDirection::Descending, true) => " DESC, ",
        };
        sql.push(expression).push(direction);
        if index == 0 && spec.field == ItemSortField::SortName {
            // `i.name` is never NULL either.
            sql.push("i.name").push(direction);
        }
    }
    sql.push("i.id");
}

/// Whether the key's expression is never NULL (a `NOT NULL` column of
/// `items`, or a `coalesce` to a value).
const fn is_never_null(field: ItemSortField) -> bool {
    matches!(
        field,
        ItemSortField::SortName
            | ItemSortField::Name
            | ItemSortField::DateCreated
            | ItemSortField::IsFolder
            | ItemSortField::PlayCount
            | ItemSortField::IsPlayed
            | ItemSortField::IsUnplayed
            | ItemSortField::IsFavoriteOrLiked
    )
}

/// A join of the first linked value of a kind (by list position) of
/// every item that has one, as `$alias.clean_value`: one pass over the
/// kind's links, where a subquery in the `ORDER BY` probed them once per
/// candidate row (all of a library's tracks for the songs list).
macro_rules! first_value_join {
    ($kind:literal, $alias:literal) => {
        concat!(
            " LEFT JOIN (SELECT DISTINCT ON (l.item_id) l.item_id, v.clean_value \
             FROM item_value_links l JOIN item_values v ON v.id = l.value_id \
             WHERE v.kind = '",
            $kind,
            "' ORDER BY l.item_id, l.position) ",
            $alias,
            " ON ",
            $alias,
            ".item_id = i.id"
        )
    };
}

/// The joins the sort keys read, each once.
pub(crate) fn push_joins(sort: &[SortSpec], sql: &mut QueryBuilder<Postgres>) {
    let mut joined: Vec<&str> = Vec::new();
    for spec in sort {
        if let Some(join) = sort_join(spec.field)
            && !joined.contains(&join)
        {
            sql.push(join);
            joined.push(join);
        }
    }
}

/// The join a sort key's expression reads, if any. Each joined row is
/// unique per item, so no item is listed twice.
const fn sort_join(field: ItemSortField) -> Option<&'static str> {
    let join = match field {
        ItemSortField::SeriesSortName => " LEFT JOIN items series ON series.id = i.series_id",
        ItemSortField::Album => " LEFT JOIN audio_items album ON album.item_id = i.id",
        ItemSortField::VideoBitRate => " LEFT JOIN item_files bitrate ON bitrate.item_id = i.id",
        ItemSortField::Artist => first_value_join!("Artist", "first_artist"),
        ItemSortField::AlbumArtist => first_value_join!("AlbumArtist", "first_album_artist"),
        ItemSortField::Studio => first_value_join!("Studio", "first_studio"),
        _ => return None,
    };
    Some(join)
}

/// The SQL for a sort key (Jellyfin's `OrderMapper`); `None` for a
/// per-user key without user data.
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
        // Without a date, January 1 of the production year.
        ItemSortField::PremiereDate => {
            "coalesce(i.premiere_date, CASE WHEN i.production_year BETWEEN 1 AND 9999 \
             THEN make_timestamptz(i.production_year, 1, 1, 0, 0, 0, 'UTC') END)"
        }
        ItemSortField::StartDate => "i.start_date",
        ItemSortField::ProductionYear => "i.production_year",
        ItemSortField::CommunityRating => "i.community_rating",
        ItemSortField::CriticRating => "i.critic_rating",
        ItemSortField::OfficialRating => "i.inherited_parental_rating_value",
        ItemSortField::Runtime => "i.run_time_ticks",
        ItemSortField::IndexNumber => "i.index_number",
        ItemSortField::ParentIndexNumber => "i.parent_index_number",
        ItemSortField::IsFolder => "i.is_folder",
        ItemSortField::Random => "random()",
        // Joined by `sort_join`.
        ItemSortField::Album => "album.album",
        ItemSortField::Artist => "first_artist.clean_value",
        ItemSortField::AlbumArtist => "first_album_artist.clean_value",
        ItemSortField::Studio => "first_studio.clean_value",
        ItemSortField::VideoBitRate => "bitrate.total_bitrate",
        ItemSortField::DatePlayed => "ud.last_played_date",
        ItemSortField::PlayCount => "coalesce(ud.play_count, 0)",
        ItemSortField::IsPlayed => "coalesce(ud.played, false)",
        ItemSortField::IsUnplayed => "NOT coalesce(ud.played, false)",
        ItemSortField::IsFavoriteOrLiked => {
            "(coalesce(ud.is_favorite, false) OR coalesce(ud.rating >= 6.5, false))"
        }
    };
    Some(expression)
}
