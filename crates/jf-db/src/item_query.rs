//! `ItemQuery`: the subset of Jellyfin's `InternalItemsQuery` that the
//! Items/UserLibrary endpoints need, translated to SQL with
//! `sqlx::QueryBuilder`.

use chrono::DateTime;
use chrono::Utc;
use jf_core::Item;
use jf_core::ItemId;
use jf_core::ItemKind;
use jf_core::MediaType;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

/// Which items under a parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentFilter {
    /// Direct children only (`parentId`, `recursive=false`).
    Children(ItemId),
    /// Every descendant (`parentId`, `recursive=true`), via the closure table.
    Descendants(ItemId),
}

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

/// Whether to compute the total number of matches (`enableTotalRecordCount`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TotalCount {
    #[default]
    Include,
    Skip,
}

/// An item query. Empty lists and `None` mean "no filter". Per-user filters
/// and sorts apply only when `user_id` is set.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ItemQuery {
    /// The user whose played/favourite data filters and sorts use.
    pub user_id: Option<Uuid>,
    pub parent: Option<ParentFilter>,
    pub ids: Vec<ItemId>,
    pub exclude_ids: Vec<ItemId>,
    pub include_kinds: Vec<ItemKind>,
    pub exclude_kinds: Vec<ItemKind>,
    pub media_types: Vec<MediaType>,
    pub series_id: Option<ItemId>,
    pub is_folder: Option<bool>,
    pub is_virtual: Option<bool>,
    pub is_played: Option<bool>,
    pub is_favorite: Option<bool>,
    /// Started but not finished (resume position > 0).
    pub is_resumable: Option<bool>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    pub years: Vec<i32>,
    /// Genre names, matched ignoring case.
    pub genres: Vec<String>,
    /// Tag names, matched ignoring case.
    pub tags: Vec<String>,
    /// Studio names, matched ignoring case.
    pub studios: Vec<String>,
    pub person_ids: Vec<Uuid>,
    /// A substring of the clean name or original title (Jellyfin's search).
    pub search_term: Option<String>,
    /// Sort name starts with (ignoring case).
    pub name_starts_with: Option<String>,
    pub min_premiere_date: Option<DateTime<Utc>>,
    pub max_premiere_date: Option<DateTime<Utc>>,
    /// Sort keys in order; empty sorts by sort name. The item id always
    /// breaks ties so pages are stable.
    pub sort: Vec<SortSpec>,
    pub start_index: u32,
    pub limit: Option<u32>,
    pub total_count: TotalCount,
}

/// One page of results.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemPage {
    /// The page's items, in order.
    pub items: Vec<Item>,
    /// All matches across pages, when asked for.
    pub total_record_count: Option<i64>,
}

impl ItemQuery {
    /// Whether the query reads the user's data (filter or sort).
    fn uses_user_data(&self) -> bool {
        let user_sort = self.sort.iter().any(|spec| {
            matches!(
                spec.field,
                ItemSortField::DatePlayed
                    | ItemSortField::PlayCount
                    | ItemSortField::IsPlayed
                    | ItemSortField::IsFavoriteOrLiked
            )
        });
        self.user_id.is_some()
            && (user_sort
                || self.is_played.is_some()
                || self.is_favorite.is_some()
                || self.is_resumable.is_some())
    }

    /// `SELECT i.id, count(*) OVER () ...` for one page.
    pub(crate) fn page_sql(&self) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new("SELECT i.id, count(*) OVER () AS total FROM items i");
        self.push_from_and_filters(&mut sql);
        self.push_order(&mut sql);
        sql.push(" OFFSET ").push_bind(i64::from(self.start_index));
        if let Some(limit) = self.limit {
            sql.push(" LIMIT ").push_bind(i64::from(limit));
        }
        sql
    }

    /// `SELECT count(*) ...` over all matches.
    pub(crate) fn count_sql(&self) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new("SELECT count(*) FROM items i");
        self.push_from_and_filters(&mut sql);
        sql
    }

    fn push_from_and_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        if self.uses_user_data() {
            sql.push(" LEFT JOIN user_data ud ON ud.user_id = ")
                .push_bind(self.user_id)
                .push(" AND ud.data_key = i.user_data_key");
        }
        if self.sorts_by_series() {
            sql.push(" LEFT JOIN items series ON series.id = i.series_id");
        }
        sql.push(" WHERE TRUE");
        self.push_structure_filters(sql);
        self.push_value_filters(sql);
        self.push_user_filters(sql);
        self.push_text_filters(sql);
    }

    fn push_structure_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        match self.parent {
            Some(ParentFilter::Children(parent)) => {
                sql.push(" AND i.parent_id = ").push_bind(parent.as_uuid());
            }
            Some(ParentFilter::Descendants(ancestor)) => {
                sql.push(" AND EXISTS (SELECT 1 FROM item_ancestors a WHERE a.item_id = i.id AND a.ancestor_id = ")
                    .push_bind(ancestor.as_uuid())
                    .push(")");
            }
            None => {}
        }
        if !self.ids.is_empty() {
            sql.push(" AND i.id = ANY(")
                .push_bind(uuids(&self.ids))
                .push(")");
        }
        if !self.exclude_ids.is_empty() {
            sql.push(" AND NOT (i.id = ANY(")
                .push_bind(uuids(&self.exclude_ids))
                .push("))");
        }
        if !self.include_kinds.is_empty() {
            let kinds: Vec<&str> = self
                .include_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect();
            sql.push(" AND i.kind = ANY(").push_bind(kinds).push(")");
        }
        if !self.exclude_kinds.is_empty() {
            let kinds: Vec<&str> = self
                .exclude_kinds
                .iter()
                .map(|kind| kind.as_str())
                .collect();
            sql.push(" AND NOT (i.kind = ANY(")
                .push_bind(kinds)
                .push("))");
        }
        if !self.media_types.is_empty() {
            let types: Vec<&str> = self
                .media_types
                .iter()
                .map(|media_type| media_type.as_str())
                .collect();
            sql.push(" AND i.media_type = ANY(")
                .push_bind(types)
                .push(")");
        }
        if let Some(series) = self.series_id {
            sql.push(" AND i.series_id = ").push_bind(series.as_uuid());
        }
        if let Some(is_folder) = self.is_folder {
            sql.push(" AND i.is_folder = ").push_bind(is_folder);
        }
        if let Some(is_virtual) = self.is_virtual {
            sql.push(" AND i.is_virtual = ").push_bind(is_virtual);
        }
    }

    fn push_value_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(index) = self.index_number {
            sql.push(" AND i.index_number = ").push_bind(index);
        }
        if let Some(index) = self.parent_index_number {
            sql.push(" AND i.parent_index_number = ").push_bind(index);
        }
        if !self.years.is_empty() {
            sql.push(" AND i.production_year = ANY(")
                .push_bind(&self.years)
                .push(")");
        }
        if let Some(min) = self.min_premiere_date {
            sql.push(" AND i.premiere_date >= ").push_bind(min);
        }
        if let Some(max) = self.max_premiere_date {
            sql.push(" AND i.premiere_date <= ").push_bind(max);
        }
        for (kind, names) in [
            ("Genre", &self.genres),
            ("Tag", &self.tags),
            ("Studio", &self.studios),
        ] {
            if names.is_empty() {
                continue;
            }
            let lowered: Vec<String> = names.iter().map(|name| name.to_lowercase()).collect();
            sql.push(
                " AND EXISTS (SELECT 1 FROM item_value_links l JOIN item_values v ON v.id = l.value_id \
                 WHERE l.item_id = i.id AND v.kind = ",
            )
            .push_bind(kind)
            .push(" AND lower(v.value) = ANY(")
            .push_bind(lowered)
            .push("))");
        }
        if !self.person_ids.is_empty() {
            sql.push(" AND EXISTS (SELECT 1 FROM item_people ip WHERE ip.item_id = i.id AND ip.person_id = ANY(")
                .push_bind(&self.person_ids)
                .push("))");
        }
    }

    fn push_user_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        if !self.uses_user_data() {
            return;
        }
        if let Some(played) = self.is_played {
            sql.push(" AND coalesce(ud.played, false) = ")
                .push_bind(played);
        }
        if let Some(favorite) = self.is_favorite {
            sql.push(" AND coalesce(ud.is_favorite, false) = ")
                .push_bind(favorite);
        }
        if let Some(resumable) = self.is_resumable {
            sql.push(" AND (coalesce(ud.playback_position_ticks, 0) > 0) = ")
                .push_bind(resumable);
        }
    }

    /// Jellyfin's search: a substring of the clean name or of the
    /// lowercased original title. A term with `% _ [ ] ^` is used as a raw
    /// `LIKE` pattern instead (SQLite has no escape character there).
    fn push_text_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(cleaned) = self.cleaned_search_term() {
            let original = self.search_term.as_deref().unwrap_or("").to_lowercase();
            if cleaned.contains(SEARCH_WILDCARDS) {
                sql.push(" AND (i.clean_name LIKE ")
                    .push_bind(format!("%{}%", cleaned.trim_matches('%')))
                    .push(" ESCAPE '' OR lower(i.original_title) LIKE ")
                    .push_bind(original)
                    .push(" ESCAPE '')");
            } else {
                sql.push(" AND (i.clean_name LIKE ")
                    .push_bind(format!("%{}%", escape_like(&cleaned)))
                    .push(" OR lower(i.original_title) LIKE ")
                    .push_bind(format!("%{}%", escape_like(&original)))
                    .push(")");
            }
        }
        if let Some(prefix) = self
            .name_starts_with
            .as_deref()
            .filter(|prefix| !prefix.is_empty())
        {
            sql.push(" AND lower(i.sort_name) LIKE ")
                .push_bind(format!("{}%", escape_like(&prefix.to_lowercase())));
        }
    }

    /// The search term as Jellyfin compares it (`GetCleanValue`).
    fn cleaned_search_term(&self) -> Option<String> {
        let term = self
            .search_term
            .as_deref()
            .filter(|term| !term.is_empty())?;
        Some(jf_core::clean_name(term))
    }

    /// Whether a sort key needs the series row joined.
    fn sorts_by_series(&self) -> bool {
        self.sort
            .iter()
            .any(|spec| spec.field == ItemSortField::SeriesSortName)
    }

    /// `ORDER BY` as Jellyfin's `ApplyOrder`: when searching, match quality
    /// first (exact, prefix + space, prefix, contains) and sort name next;
    /// a leading sort-name key is followed by the name; NULLs first
    /// ascending and last descending (SQLite's order); the id last.
    fn push_order(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push(" ORDER BY ");
        let cleaned = self.cleaned_search_term();
        if let Some(term) = &cleaned {
            let escaped = escape_like(term);
            sql.push("CASE WHEN i.clean_name = ")
                .push_bind(term.clone())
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
        let mut sort = Vec::with_capacity(self.sort.len() + 1);
        if cleaned.is_some() || self.sort.is_empty() {
            sort.push(sort_name);
        }
        sort.extend_from_slice(&self.sort);
        let user_data = self.uses_user_data();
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
}

/// The SQL for a sort key; `None` for a per-user key without user data.
const fn sort_expression(field: ItemSortField, user_data: bool) -> Option<&'static str> {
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
        ItemSortField::DatePlayed
        | ItemSortField::PlayCount
        | ItemSortField::IsPlayed
        | ItemSortField::IsFavoriteOrLiked
            if !user_data =>
        {
            return None;
        }
        ItemSortField::DatePlayed => "ud.last_played_date",
        ItemSortField::PlayCount => "coalesce(ud.play_count, 0)",
        ItemSortField::IsPlayed => "coalesce(ud.played, false)",
        ItemSortField::IsFavoriteOrLiked => {
            "(coalesce(ud.is_favorite, false) OR coalesce(ud.likes, false))"
        }
    };
    Some(expression)
}

fn uuids(ids: &[ItemId]) -> Vec<Uuid> {
    ids.iter().map(|id| id.as_uuid()).collect()
}

/// Characters that make Jellyfin treat a search term as a `LIKE` pattern.
const SEARCH_WILDCARDS: [char; 5] = ['%', '_', '[', ']', '^'];

/// Escapes `%`, `_` and `\` for a `LIKE` pattern (default escape `\`).
fn escape_like(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '%' | '_' | '\\') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}
