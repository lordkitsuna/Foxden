//! `ItemQuery`: the subset of Jellyfin's `InternalItemsQuery` that the
//! Items/UserLibrary endpoints need, translated to SQL with
//! `sqlx::QueryBuilder`.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ImageType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use foxden_core::MediaType;
use foxden_core::SeriesStatus;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::ContentRestrictions;
use crate::ItemLists;
use crate::PresenceFilters;
use crate::RatingFilters;
use crate::SortSpec;
use crate::ValueFilters;
use crate::VideoFilters;
use crate::content_restrictions::LibraryScope;
use crate::name_filters;
use crate::sort_spec;
use crate::value_filters;

/// Which items under a parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParentFilter {
    /// Direct children only (`parentId`, `recursive=false`).
    Children(ItemId),
    /// Every descendant (`parentId`, `recursive=true`), via the closure table.
    Descendants(ItemId),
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
    /// What the user may see, always applied; `None` for requests without
    /// a user (API keys), which see everything.
    pub restrictions: Option<ContentRestrictions>,
    pub parent: Option<ParentFilter>,
    /// Descendants of any of these (`AncestorIds`).
    pub ancestor_ids: Vec<ItemId>,
    /// Which of the `Descendants` parent and `ancestor_ids` are libraries;
    /// the repository fills it before each query (`known_libraries`).
    /// Items under libraries are found by their `top_parent_id` then, not
    /// through `item_ancestors`: a library holds most items, and probing
    /// the ancestor table for each costs four times as much (P24.2b).
    pub known_libraries: Vec<ItemId>,
    pub ids: Vec<ItemId>,
    pub exclude_ids: Vec<ItemId>,
    /// Leaves out what this user hid from Continue Watching and Next Up
    /// (ADR 0026): the hidden items and the episodes of hidden series.
    pub hidden_by: Option<Uuid>,
    /// Items with an image of any of these types (`ImageTypes`).
    pub image_types: Vec<ImageType>,
    pub include_kinds: Vec<ItemKind>,
    pub exclude_kinds: Vec<ItemKind>,
    pub media_types: Vec<MediaType>,
    pub series_id: Option<ItemId>,
    /// Items of any of these series (by `series_id`, which
    /// `items_series_order` serves, not through `item_ancestors`).
    pub series_ids: Vec<ItemId>,
    pub series_statuses: Vec<SeriesStatus>,
    pub is_folder: Option<bool>,
    pub is_virtual: Option<bool>,
    pub is_locked: Option<bool>,
    /// Premiere date in the future (`Some(false)`: in the past; items
    /// without a date match neither, as in Jellyfin).
    pub is_unaired: Option<bool>,
    pub is_played: Option<bool>,
    pub is_favorite: Option<bool>,
    /// Rated at least 6.5 (`Some(false)`: rated below; ADR 0015).
    pub is_liked: Option<bool>,
    /// Favourite or liked (ADR 0015: Jellyfin checks only favourites).
    pub is_favorite_or_liked: Option<bool>,
    /// Started but not finished (resume position > 0).
    pub is_resumable: Option<bool>,
    pub index_number: Option<i32>,
    pub parent_index_number: Option<i32>,
    /// Season number other than this (items without one pass).
    pub parent_index_number_not: Option<i32>,
    /// At or after this season and episode (`MinParentAndIndexNumber`).
    pub min_season_episode: Option<SeasonEpisode>,
    pub years: Vec<i32>,
    pub values: ValueFilters,
    pub ratings: RatingFilters,
    pub presence: PresenceFilters,
    pub video: VideoFilters,
    /// A substring of the clean name or original title (Jellyfin's search).
    pub search_term: Option<String>,
    /// Sort name starts with (ignoring case).
    pub name_starts_with: Option<String>,
    /// Sort name at or after (ignoring case).
    pub name_starts_with_or_greater: Option<String>,
    /// Sort name before (ignoring case).
    pub name_less_than: Option<String>,
    pub min_premiere_date: Option<DateTime<Utc>>,
    pub max_premiere_date: Option<DateTime<Utc>>,
    /// Saved at or after (items never saved don't match).
    pub min_date_last_saved: Option<DateTime<Utc>>,
    /// Added at or after.
    pub min_date_created: Option<DateTime<Utc>>,
    /// With no parent and no ids, by-name items (genres, people, ...) pass
    /// the user's library limit too (`IncludeItemsByName`).
    pub include_by_name: bool,
    /// By-name items whose name (clean) an item matching this query uses
    /// as one of these values (`GetItemValues`).
    pub used_by: Option<UsedBy>,
    /// Sort keys in order; empty sorts by sort name. The item id always
    /// breaks ties so pages are stable.
    pub sort: Vec<SortSpec>,
    pub start_index: u32,
    pub limit: Option<u32>,
    pub total_count: TotalCount,
    /// The lists the page's items are loaded with (all by default).
    pub lists: ItemLists,
}

/// Items whose values name by-name items: the genres, studios or artists
/// (by value kind: `Genre`, `Studio`, `Artist`, `AlbumArtist`) of the
/// items matching `items`.
#[derive(Debug, Clone, PartialEq)]
pub struct UsedBy {
    pub items: Box<ItemQuery>,
    pub value_kinds: Vec<String>,
}

/// A season and episode number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeasonEpisode {
    pub season: i32,
    pub episode: i32,
}

/// One page of results.
#[derive(Debug, Clone, PartialEq)]
pub struct ItemPage {
    /// The page's items, in order.
    pub items: Vec<Item>,
    /// All matches across pages, when asked for.
    pub total_record_count: Option<i64>,
}

impl UsedBy {
    /// Whether the by-name item `i` is used: checked one by-name item at
    /// a time and stopping at the first use, as a value is used by many
    /// items (an album artist by every track) and listing every use
    /// first took ten times as long (P24.2c). `by_name` names the outer
    /// row, as the inner query's items are `i` too.
    fn push_used(&self, sql: &mut QueryBuilder<Postgres>) {
        sql.push(
            "(SELECT EXISTS (SELECT 1 FROM item_values v \
             JOIN item_value_links l ON l.value_id = v.id JOIN items i ON i.id = l.item_id",
        );
        self.items.push_from_and_filters(sql);
        sql.push(" AND v.clean_value = by_name.clean_name AND v.kind = ANY(")
            .push_bind(self.value_kinds.clone())
            .push(")) FROM (SELECT i.clean_name) by_name)");
    }
}

impl ItemQuery {
    /// Whether the query reads the user's data (filter or sort).
    pub(crate) fn uses_user_data(&self) -> bool {
        let user_sort = self.sort.iter().any(|spec| spec.field.is_per_user());
        self.user_id.is_some()
            && (user_sort
                || self.is_played.is_some()
                || self.is_favorite.is_some()
                || self.is_liked.is_some()
                || self.is_favorite_or_liked.is_some()
                || self.is_resumable.is_some())
    }

    /// `SELECT i.id ...` for one page, with `count(*) OVER () AS total`
    /// only when `total` asks for it: counting reads every match, where a
    /// sorted index could stop at the end of the page.
    pub(crate) fn page_sql(&self, total: TotalCount) -> QueryBuilder<Postgres> {
        self.page_sql_after("", total)
    }

    /// [`Self::page_sql`] after `prefix` (`EXPLAIN ...`).
    pub(crate) fn page_sql_after(&self, prefix: &str, total: TotalCount) -> QueryBuilder<Postgres> {
        let columns = match total {
            TotalCount::Include => "i.id, count(*) OVER () AS total",
            TotalCount::Skip => "i.id",
        };
        let mut sql = QueryBuilder::new(format!("{prefix}SELECT {columns} FROM items i"));
        self.push_from_and_filters(&mut sql);
        sort_spec::push_order(self, self.uses_user_data(), &mut sql);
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

    /// Per ancestor: its visible descendants matching the query, and how
    /// many of those `self.user_id` has not played. Grouped queries act
    /// like queries under a parent for the user's library access.
    pub(crate) fn descendant_counts_sql(&self, ancestors: &[ItemId]) -> QueryBuilder<Postgres> {
        self.descendant_counts_sql_after("", ancestors)
    }

    /// [`Self::descendant_counts_sql`] after `prefix` (`EXPLAIN ...`).
    pub(crate) fn descendant_counts_sql_after(
        &self,
        prefix: &str,
        ancestors: &[ItemId],
    ) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new(
            prefix.to_owned()
                + "SELECT anc.ancestor_id AS group_id, count(*) AS total, \
             count(*) FILTER (WHERE NOT coalesce(played.played, false)) AS unplayed \
             FROM items i JOIN item_ancestors anc ON anc.item_id = i.id AND anc.ancestor_id = ANY(",
        );
        sql.push_bind(value_filters::uuids(ancestors))
            .push(") LEFT JOIN user_data played ON played.user_id = ")
            .push_bind(self.user_id)
            .push(" AND played.data_key = i.user_data_key");
        self.push_joins_and_filters(LibraryScope::NotInOthers, &mut sql);
        sql.push(" GROUP BY anc.ancestor_id");
        sql
    }

    /// Like [`Self::descendant_counts_sql`], over the linked children of
    /// `parents` (playlists, collections).
    pub(crate) fn linked_counts_sql(&self, parents: &[ItemId]) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new(
            "SELECT lc.parent_id AS group_id, count(*) AS total, \
             count(*) FILTER (WHERE NOT coalesce(played.played, false)) AS unplayed \
             FROM items i JOIN linked_children lc ON lc.child_id = i.id AND lc.parent_id = ANY(",
        );
        sql.push_bind(value_filters::uuids(parents))
            .push(") LEFT JOIN user_data played ON played.user_id = ")
            .push_bind(self.user_id)
            .push(" AND played.data_key = i.user_data_key");
        self.push_joins_and_filters(LibraryScope::NotInOthers, &mut sql);
        sql.push(" GROUP BY lc.parent_id");
        sql
    }

    /// The newest `date_created` of each group of matches (grouped by
    /// `group_key`, an expression over `i`), newest groups first, `limit`
    /// of them; then the oldest of those dates.
    pub(crate) fn latest_groups_sql(&self, group_key: &str, limit: u32) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new(
            "SELECT min(newest) FROM (SELECT max(i.date_created) AS newest FROM items i",
        );
        self.push_from_and_filters(&mut sql);
        sql.push(" GROUP BY ")
            .push(group_key)
            .push(" ORDER BY newest DESC LIMIT ")
            .push_bind(i64::from(limit))
            .push(") groups");
        sql
    }

    /// The distinct production years (above 0) of the matches, ascending.
    pub(crate) fn years_sql(&self) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new("SELECT DISTINCT i.production_year FROM items i");
        self.push_from_and_filters(&mut sql);
        sql.push(" AND i.production_year > 0 ORDER BY i.production_year");
        sql
    }

    /// The distinct values of `value_kind` (`Genre`, `Tag`, ...) the
    /// matches use.
    pub(crate) fn distinct_values_sql(&self, value_kind: &str) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new(
            "SELECT DISTINCT v.value FROM items i \
             JOIN item_value_links l ON l.item_id = i.id JOIN item_values v ON v.id = l.value_id",
        );
        self.push_from_and_filters(&mut sql);
        sql.push(" AND v.kind = ").push_bind(value_kind.to_owned());
        sql
    }

    /// The distinct non-blank official ratings of the matches.
    pub(crate) fn official_ratings_sql(&self) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new("SELECT DISTINCT i.official_rating FROM items i");
        self.push_from_and_filters(&mut sql);
        sql.push(" AND btrim(i.official_rating) <> ''");
        sql
    }

    /// Per parent: its direct children matching the query.
    pub(crate) fn child_counts_sql(&self, parents: &[ItemId]) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new(
            "SELECT i.parent_id AS group_id, count(*) AS total, 0::bigint AS unplayed FROM items i",
        );
        self.push_joins_and_filters(LibraryScope::NotInOthers, &mut sql);
        sql.push(" AND i.parent_id = ANY(")
            .push_bind(value_filters::uuids(parents))
            .push(") GROUP BY i.parent_id");
        sql
    }

    pub(crate) fn push_from_and_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        // Jellyfin limits a query to the user's libraries only when it
        // names no parent and no items (`AddUserToQuery`); then a parent
        // must be visible, and listed items outside the user's libraries
        // are dropped here (ADR 0015).
        let scope = if self.parent.is_none() && self.ids.is_empty() {
            if self.include_by_name {
                LibraryScope::InsideOrByName
            } else {
                LibraryScope::Inside
            }
        } else {
            LibraryScope::NotInOthers
        };
        self.push_joins_and_filters(scope, sql);
    }

    fn push_joins_and_filters(&self, scope: LibraryScope, sql: &mut QueryBuilder<Postgres>) {
        if self.uses_user_data() {
            sql.push(" LEFT JOIN user_data ud ON ud.user_id = ")
                .push_bind(self.user_id)
                .push(" AND ud.data_key = i.user_data_key");
        }
        sort_spec::push_joins(&self.sort, sql);
        sql.push(" WHERE TRUE");
        if let Some(restrictions) = &self.restrictions {
            restrictions.push_conditions(scope, sql);
        }
        self.push_structure_filters(sql);
        self.push_value_filters(sql);
        self.values.push_conditions(sql);
        self.ratings.push_conditions(sql);
        self.presence.push_conditions(sql);
        self.video.push_conditions(sql);
        self.push_user_filters(sql);
        name_filters::push_conditions(self, sql);
        if let Some(used_by) = &self.used_by {
            sql.push(" AND ");
            used_by.push_used(sql);
        }
    }

    /// Per clean value and item kind: how many items matching the query
    /// use one of `value_kinds` with that value, for `clean_values`.
    pub(crate) fn value_counts_sql(
        &self,
        value_kinds: &[String],
        clean_values: &[String],
    ) -> QueryBuilder<Postgres> {
        let mut sql = QueryBuilder::new(
            "SELECT v.clean_value, i.kind, count(DISTINCT i.id) AS items FROM items i \
             JOIN item_value_links l ON l.item_id = i.id JOIN item_values v ON v.id = l.value_id",
        );
        self.push_from_and_filters(&mut sql);
        sql.push(" AND v.kind = ANY(")
            .push_bind(value_kinds.to_vec())
            .push(") AND v.clean_value = ANY(")
            .push_bind(clean_values.to_vec())
            .push(") GROUP BY v.clean_value, i.kind");
        sql
    }

    fn push_structure_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        match self.parent {
            Some(ParentFilter::Children(parent)) => {
                sql.push(" AND i.parent_id = ").push_bind(parent.as_uuid());
            }
            Some(ParentFilter::Descendants(ancestor))
                if self.known_libraries.contains(&ancestor) =>
            {
                // A library is its own top parent, not its own ancestor.
                sql.push(" AND i.top_parent_id = ")
                    .push_bind(ancestor.as_uuid())
                    .push(" AND i.id <> ")
                    .push_bind(ancestor.as_uuid());
            }
            Some(ParentFilter::Descendants(ancestor)) => {
                sql.push(" AND EXISTS (SELECT 1 FROM item_ancestors a WHERE a.item_id = i.id AND a.ancestor_id = ")
                    .push_bind(ancestor.as_uuid())
                    .push(")");
            }
            None => {}
        }
        let all_libraries = self
            .ancestor_ids
            .iter()
            .all(|id| self.known_libraries.contains(id));
        if let ([library], true) = (self.ancestor_ids.as_slice(), all_libraries) {
            // An equality, not `= ANY` of one: only then may PostgreSQL
            // read `items_library_date_created` in order (Latest).
            sql.push(" AND i.top_parent_id = ")
                .push_bind(library.as_uuid())
                .push(" AND i.id <> ")
                .push_bind(library.as_uuid());
        } else if !self.ancestor_ids.is_empty() && all_libraries {
            let ids = value_filters::uuids(&self.ancestor_ids);
            sql.push(" AND i.top_parent_id = ANY(")
                .push_bind(ids.clone())
                .push(") AND NOT (i.id = ANY(")
                .push_bind(ids)
                .push("))");
        } else if !self.ancestor_ids.is_empty() {
            sql.push(" AND EXISTS (SELECT 1 FROM item_ancestors a WHERE a.item_id = i.id AND a.ancestor_id = ANY(")
                .push_bind(value_filters::uuids(&self.ancestor_ids))
                .push("))");
        }
        if !self.ids.is_empty() {
            sql.push(" AND i.id = ANY(")
                .push_bind(value_filters::uuids(&self.ids))
                .push(")");
        }
        if !self.exclude_ids.is_empty() {
            sql.push(" AND NOT (i.id = ANY(")
                .push_bind(value_filters::uuids(&self.exclude_ids))
                .push("))");
        }
        if !self.image_types.is_empty() {
            let types: Vec<&str> = self.image_types.iter().map(|kind| kind.as_str()).collect();
            sql.push(" AND EXISTS (SELECT 1 FROM item_images im WHERE im.item_id = i.id AND im.image_type = ANY(")
                .push_bind(types)
                .push("))");
        }
        if let Some(user) = self.hidden_by {
            sql.push(" AND NOT EXISTS (SELECT 1 FROM hidden_resume_items h WHERE h.user_id = ")
                .push_bind(user)
                .push(" AND (h.item_id = i.id OR h.item_id = i.series_id))");
        }
        for (column, value) in [
            ("i.is_folder", self.is_folder),
            ("i.is_virtual", self.is_virtual),
            ("i.is_locked", self.is_locked),
        ] {
            if let Some(value) = value {
                sql.push(" AND ").push(column).push(" = ").push_bind(value);
            }
        }
        self.push_kind_filters(sql);
    }

    /// Item kinds, media types and series.
    fn push_kind_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        if let [kind] = self.include_kinds.as_slice() {
            // An equality, not `= ANY` of one: only then may PostgreSQL
            // read `items_kind_sort_name` or `items_kind_date_created` in
            // order and stop at the end of the page.
            sql.push(" AND i.kind = ").push_bind(kind.as_str());
        } else if !self.include_kinds.is_empty() {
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
        if let [series] = self.series_ids.as_slice() {
            sql.push(" AND i.series_id = ").push_bind(series.as_uuid());
        } else if !self.series_ids.is_empty() {
            sql.push(" AND i.series_id = ANY(")
                .push_bind(value_filters::uuids(&self.series_ids))
                .push(")");
        }
        if !self.series_statuses.is_empty() {
            let statuses: Vec<&str> = self
                .series_statuses
                .iter()
                .map(|status| status.as_str())
                .collect();
            sql.push(
                " AND EXISTS (SELECT 1 FROM series s WHERE s.item_id = i.id AND s.status = ANY(",
            )
            .push_bind(statuses)
            .push("))");
        }
    }

    fn push_value_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        if let Some(index) = self.index_number {
            sql.push(" AND i.index_number = ").push_bind(index);
        }
        if let Some(index) = self.parent_index_number {
            sql.push(" AND i.parent_index_number = ").push_bind(index);
        }
        if let Some(index) = self.parent_index_number_not {
            sql.push(" AND i.parent_index_number IS DISTINCT FROM ")
                .push_bind(index);
        }
        if let Some(min) = self.min_season_episode {
            sql.push(" AND (i.parent_index_number > ")
                .push_bind(min.season)
                .push(" OR (i.parent_index_number = ")
                .push_bind(min.season)
                .push(" AND i.index_number >= ")
                .push_bind(min.episode)
                .push("))");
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
        if let Some(min) = self.min_date_last_saved {
            sql.push(" AND i.date_last_saved >= ").push_bind(min);
        }
        if let Some(min) = self.min_date_created {
            sql.push(" AND i.date_created >= ").push_bind(min);
        }
        match self.is_unaired {
            Some(true) => {
                sql.push(" AND i.premiere_date >= now()");
            }
            Some(false) => {
                sql.push(" AND i.premiere_date < now()");
            }
            None => {}
        }
    }

    fn push_user_filters(&self, sql: &mut QueryBuilder<Postgres>) {
        if !self.uses_user_data() {
            return;
        }
        // (condition, its negation): a missing user data row is false.
        // Asking for true writes the bare condition, so PostgreSQL may
        // start from the user's few matching rows (`user_data_resume`,
        // `user_data_favorites`) instead of joining every item: a bound
        // `= $n` or a `coalesce` hides that only rows with data match.
        let filters = [
            (
                "ud.played",
                "NOT coalesce(ud.played, false)",
                self.is_played,
            ),
            (
                "ud.is_favorite",
                "NOT coalesce(ud.is_favorite, false)",
                self.is_favorite,
            ),
            (
                "(ud.is_favorite OR ud.rating >= 6.5)",
                "NOT (coalesce(ud.is_favorite, false) OR coalesce(ud.rating >= 6.5, false))",
                self.is_favorite_or_liked,
            ),
            (
                "ud.playback_position_ticks > 0",
                "NOT coalesce(ud.playback_position_ticks > 0, false)",
                self.is_resumable,
            ),
        ];
        for (condition, negation, wanted) in filters {
            match wanted {
                Some(true) => sql.push(" AND ").push(condition),
                Some(false) => sql.push(" AND ").push(negation),
                None => continue,
            };
        }
        // Unrated items are neither liked nor disliked.
        if let Some(liked) = self.is_liked {
            sql.push(" AND (ud.rating >= 6.5) = ").push_bind(liked);
        }
    }
}
