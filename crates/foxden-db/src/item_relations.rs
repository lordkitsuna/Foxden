//! Lookups the DTO builder makes for a page of items: how many extras of
//! each kind the items own, which artist items carry given names, and
//! the items under folders, counted per folder.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ExtraType;
use foxden_core::Item;
use foxden_core::ItemId;
use foxden_core::ItemKind;
use sqlx::Postgres;
use sqlx::QueryBuilder;
use uuid::Uuid;

use crate::Error;
use crate::ItemQuery;
use crate::ItemRepository;
use crate::known_libraries;

/// How many extras of one kind an item owns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExtraCount {
    pub owner: ItemId,
    pub extra_type: ExtraType,
    pub count: i64,
}

/// How many other versions an item has (ADR 0080).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VersionCount {
    pub owner: ItemId,
    pub versions: i64,
}

/// A `MusicArtist` item and its exact name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NamedItem {
    pub id: ItemId,
    pub name: String,
}

/// How latest items group (Jellyfin groups by the stored series name or
/// album; we group by the linked series or the parent folder).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatestGroup {
    /// Episodes by series.
    Series,
    /// Songs by album.
    Album,
}

impl LatestGroup {
    const fn key(self) -> &'static str {
        match self {
            Self::Series => "i.series_id",
            Self::Album => "i.parent_id",
        }
    }
}

/// How many items of one kind use one value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueCount {
    pub clean_value: String,
    pub kind: ItemKind,
    pub items: i64,
}

/// Items under one folder that match a query.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderCount {
    pub folder: ItemId,
    pub total: i64,
    /// Of those, the ones the query's user has not played (0 for child
    /// counts).
    pub unplayed: i64,
}

/// The `EXPLAIN` options of the plan methods.
const EXPLAIN: &str = "EXPLAIN (ANALYZE, BUFFERS) ";

impl ItemRepository<'_> {
    /// For each of `folders`, its descendants matching `query` (whose
    /// parent is ignored), and how many of them the query's user has not
    /// played. Folders without matches are left out.
    ///
    /// # Errors
    /// The query fails.
    pub async fn descendant_counts(
        &self,
        query: &ItemQuery,
        folders: &[ItemId],
    ) -> Result<Vec<FolderCount>, Error> {
        let query = known_libraries::fill(self.pool, query).await?;
        self.folder_counts(query.descendant_counts_sql(folders))
            .await
    }

    /// For each of `parents` (playlists, collections), its linked
    /// children matching `query`, and how many of them the query's user
    /// has not played. Parents without matches are left out.
    ///
    /// # Errors
    /// The query fails.
    pub async fn linked_counts(
        &self,
        query: &ItemQuery,
        parents: &[ItemId],
    ) -> Result<Vec<FolderCount>, Error> {
        let query = known_libraries::fill(self.pool, query).await?;
        self.folder_counts(query.linked_counts_sql(parents)).await
    }

    /// PostgreSQL's plan for the page of `query`, run (`EXPLAIN (ANALYZE,
    /// BUFFERS)`), for performance reviews (`docs/performance.md`).
    ///
    /// # Errors
    /// The query fails.
    pub async fn explain(&self, query: &ItemQuery) -> Result<String, Error> {
        let query = known_libraries::fill(self.pool, query).await?;
        self.plan(query.page_sql_after(EXPLAIN, query.total_count))
            .await
    }

    /// PostgreSQL's plan for [`Self::descendant_counts`], run.
    ///
    /// # Errors
    /// The query fails.
    pub async fn explain_descendant_counts(
        &self,
        query: &ItemQuery,
        folders: &[ItemId],
    ) -> Result<String, Error> {
        let query = known_libraries::fill(self.pool, query).await?;
        self.plan(query.descendant_counts_sql_after(EXPLAIN, folders))
            .await
    }

    async fn plan(&self, mut sql: QueryBuilder<Postgres>) -> Result<String, Error> {
        use sqlx::Row;

        let rows = sql.build().fetch_all(self.pool).await?;
        let mut lines = Vec::with_capacity(rows.len());
        for row in rows {
            lines.push(row.try_get::<String, _>(0)?);
        }
        Ok(lines.join("\n"))
    }

    /// Jellyfin's latest-items cut-off (`GetLatestItemList`): grouping the
    /// matches of `query` by `group`, the newest date added of each of the
    /// `limit` most recently added groups; returns the oldest of those
    /// dates, or `None` without matches.
    ///
    /// # Errors
    /// The query fails.
    pub async fn latest_groups_cutoff(
        &self,
        query: &ItemQuery,
        group: LatestGroup,
        limit: u32,
    ) -> Result<Option<DateTime<Utc>>, Error> {
        use sqlx::Row;

        let query = known_libraries::fill(self.pool, query).await?;
        let mut sql = query.latest_groups_sql(group.key(), limit);
        let row = sql.build().fetch_one(self.pool).await?;
        Ok(row.try_get(0)?)
    }

    /// The production years of the items matching `query`, ascending.
    ///
    /// # Errors
    /// The query fails.
    pub async fn production_years(&self, query: &ItemQuery) -> Result<Vec<i32>, Error> {
        use sqlx::Row;

        let query = known_libraries::fill(self.pool, query).await?;
        let mut sql = query.years_sql();
        let rows = sql.build().fetch_all(self.pool).await?;
        let mut years = Vec::with_capacity(rows.len());
        for row in rows {
            years.push(row.try_get::<i32, _>(0)?);
        }
        Ok(years)
    }

    /// The distinct values of `value_kind` the items matching `query` use
    /// (unordered).
    ///
    /// # Errors
    /// The query fails.
    pub async fn distinct_values(
        &self,
        query: &ItemQuery,
        value_kind: &str,
    ) -> Result<Vec<String>, Error> {
        use sqlx::Row;

        let query = known_libraries::fill(self.pool, query).await?;
        let mut sql = query.distinct_values_sql(value_kind);
        let rows = sql.build().fetch_all(self.pool).await?;
        let mut values = Vec::with_capacity(rows.len());
        for row in rows {
            values.push(row.try_get::<String, _>(0)?);
        }
        Ok(values)
    }

    /// The distinct official ratings of the items matching `query`
    /// (unordered).
    ///
    /// # Errors
    /// The query fails.
    pub async fn official_ratings(&self, query: &ItemQuery) -> Result<Vec<String>, Error> {
        use sqlx::Row;

        let query = known_libraries::fill(self.pool, query).await?;
        let mut sql = query.official_ratings_sql();
        let rows = sql.build().fetch_all(self.pool).await?;
        let mut ratings = Vec::with_capacity(rows.len());
        for row in rows {
            ratings.push(row.try_get::<String, _>(0)?);
        }
        Ok(ratings)
    }

    /// For each of `folders`, its direct children matching `query`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn child_counts(
        &self,
        query: &ItemQuery,
        folders: &[ItemId],
    ) -> Result<Vec<FolderCount>, Error> {
        let query = known_libraries::fill(self.pool, query).await?;
        self.folder_counts(query.child_counts_sql(folders)).await
    }

    async fn folder_counts(
        &self,
        mut sql: QueryBuilder<Postgres>,
    ) -> Result<Vec<FolderCount>, Error> {
        use sqlx::Row;

        let rows = sql.build().fetch_all(self.pool).await?;
        let mut counts = Vec::with_capacity(rows.len());
        for row in rows {
            counts.push(FolderCount {
                folder: ItemId::from_uuid(row.try_get::<Uuid, _>("group_id")?),
                total: row.try_get("total")?,
                unplayed: row.try_get("unplayed")?,
            });
        }
        Ok(counts)
    }

    /// The extras owned by `owners`, counted by kind (`GetExtras`).
    ///
    /// # Errors
    /// The query fails or a stored extra type is unknown.
    pub async fn extra_counts(&self, owners: &[ItemId]) -> Result<Vec<ExtraCount>, Error> {
        let owners: Vec<Uuid> = owners.iter().map(|id| id.as_uuid()).collect();
        let rows = sqlx::query!(
            r#"SELECT owner_id AS "owner_id!", extra_type AS "extra_type!", count(*) AS "count!"
               FROM items
               WHERE owner_id = ANY($1) AND extra_type IS NOT NULL
               GROUP BY owner_id, extra_type"#,
            &owners,
        )
        .fetch_all(self.pool)
        .await?;
        let mut counts = Vec::with_capacity(rows.len());
        for row in rows {
            counts.push(ExtraCount {
                owner: ItemId::from_uuid(row.owner_id),
                extra_type: row.extra_type.parse()?,
                count: row.count,
            });
        }
        Ok(counts)
    }

    /// The other versions of `owners` (ADR 0080: items they own that are
    /// no extras), counted per owner.
    ///
    /// # Errors
    /// The query fails.
    pub async fn version_counts(&self, owners: &[ItemId]) -> Result<Vec<VersionCount>, Error> {
        let owners: Vec<Uuid> = owners.iter().map(|id| id.as_uuid()).collect();
        let rows = sqlx::query!(
            r#"SELECT owner_id AS "owner_id!", count(*) AS "count!"
               FROM items
               WHERE owner_id = ANY($1) AND extra_type IS NULL
               GROUP BY owner_id"#,
            &owners,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| VersionCount {
                owner: ItemId::from_uuid(row.owner_id),
                versions: row.count,
            })
            .collect())
    }

    /// The other versions of `owners` (ADR 0080), by owner and path.
    ///
    /// # Errors
    /// A query fails or a stored value is not valid.
    pub async fn versions_of(&self, owners: &[ItemId]) -> Result<Vec<Item>, Error> {
        let owners: Vec<Uuid> = owners.iter().map(|id| id.as_uuid()).collect();
        let ids = sqlx::query_scalar!(
            r#"SELECT id FROM items WHERE owner_id = ANY($1) AND extra_type IS NULL
               ORDER BY owner_id, path, id"#,
            &owners,
        )
        .fetch_all(self.pool)
        .await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let ids: Vec<ItemId> = ids.into_iter().map(ItemId::from_uuid).collect();
        self.get_many(&ids).await
    }

    /// The extras `owner` owns, by sort name (`GetExtras`).
    ///
    /// # Errors
    /// A query fails or a stored value is not valid.
    pub async fn extras(&self, owner: ItemId) -> Result<Vec<Item>, Error> {
        let ids = sqlx::query_scalar!(
            r#"SELECT id FROM items WHERE owner_id = $1 AND extra_type IS NOT NULL
               ORDER BY sort_name, id"#,
            owner.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        let ids: Vec<ItemId> = ids.into_iter().map(ItemId::from_uuid).collect();
        self.get_many(&ids).await
    }

    /// The series with episodes under `ancestors` that `user` played (at
    /// or after `cutoff`, if any), most recently played first
    /// (`GetNextUpSeriesKeys`).
    ///
    /// # Errors
    /// A query fails.
    pub async fn recently_played_series(
        &self,
        user: Uuid,
        ancestors: &[ItemId],
        cutoff: Option<DateTime<Utc>>,
    ) -> Result<Vec<ItemId>, Error> {
        let under = ItemQuery {
            ancestor_ids: ancestors.to_vec(),
            ..ItemQuery::default()
        };
        let under = known_libraries::fill(self.pool, &under).await?;
        let all_libraries = ancestors
            .iter()
            .all(|id| under.known_libraries.contains(id));
        let ancestors: Vec<Uuid> = ancestors.iter().map(|id| id.as_uuid()).collect();
        // Both start from the user's played episodes, then check each
        // one: libraries match most items, and a semi-join on them (the
        // generic plan's choice) reads every one. Under libraries an
        // episode's library is its `top_parent_id` (P24.2b); other
        // folders need its ancestors, a probe per played episode.
        let rows = if all_libraries {
            sqlx::query_scalar!(
                r#"WITH played AS MATERIALIZED (
                       SELECT i.top_parent_id, i.series_id, ud.last_played_date
                       FROM user_data ud
                       JOIN items i ON i.user_data_key = ud.data_key
                       WHERE ud.user_id = $1 AND ud.last_played_date IS NOT NULL
                         AND ($3::timestamptz IS NULL OR ud.last_played_date >= $3)
                         AND i.kind = 'Episode' AND i.series_id IS NOT NULL)
                   SELECT p.series_id AS "series_id!"
                   FROM played p
                   WHERE p.top_parent_id = ANY($2)
                   GROUP BY p.series_id
                   ORDER BY max(p.last_played_date) DESC, p.series_id"#,
                user,
                &ancestors,
                cutoff,
            )
            .fetch_all(self.pool)
            .await?
        } else {
            sqlx::query_scalar!(
                r#"WITH played AS MATERIALIZED (
                       SELECT i.id, i.series_id, ud.last_played_date
                       FROM user_data ud
                       JOIN items i ON i.user_data_key = ud.data_key
                       WHERE ud.user_id = $1 AND ud.last_played_date IS NOT NULL
                         AND ($3::timestamptz IS NULL OR ud.last_played_date >= $3)
                         AND i.kind = 'Episode' AND i.series_id IS NOT NULL)
                   SELECT p.series_id AS "series_id!"
                   FROM played p
                   WHERE ARRAY(SELECT a.ancestor_id FROM item_ancestors a
                               WHERE a.item_id = p.id) && $2
                   GROUP BY p.series_id
                   ORDER BY max(p.last_played_date) DESC, p.series_id"#,
                user,
                &ancestors,
                cutoff,
            )
            .fetch_all(self.pool)
            .await?
        };
        Ok(rows.into_iter().map(ItemId::from_uuid).collect())
    }

    /// For each of `clean_values`: how many items matching `query` of each
    /// kind use it as one of `value_kinds` (the `ItemCounts` of the
    /// by-name lists).
    ///
    /// # Errors
    /// The query fails or a stored kind is unknown.
    pub async fn value_counts(
        &self,
        query: &ItemQuery,
        value_kinds: &[String],
        clean_values: &[String],
    ) -> Result<Vec<ValueCount>, Error> {
        use sqlx::Row;

        let query = known_libraries::fill(self.pool, query).await?;
        let mut sql = query.value_counts_sql(value_kinds, clean_values);
        let rows = sql.build().fetch_all(self.pool).await?;
        let mut counts = Vec::with_capacity(rows.len());
        for row in rows {
            counts.push(ValueCount {
                clean_value: row.try_get("clean_value")?,
                kind: row.try_get::<String, _>("kind")?.parse()?,
                items: row.try_get("items")?,
            });
        }
        Ok(counts)
    }

    /// The `MusicArtist` items named exactly one of `names`
    /// (`FindArtists`), ordered by name and id.
    ///
    /// # Errors
    /// The query fails.
    pub async fn artists_named(&self, names: &[String]) -> Result<Vec<NamedItem>, Error> {
        let rows = sqlx::query!(
            "SELECT id, name FROM items WHERE kind = 'MusicArtist' AND name = ANY($1)
             ORDER BY name, id",
            names,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| NamedItem {
                id: ItemId::from_uuid(row.id),
                name: row.name,
            })
            .collect())
    }
}
