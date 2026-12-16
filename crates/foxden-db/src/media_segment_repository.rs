//! `MediaSegmentRepository`: the `media_segments` table, the skippable
//! parts a provider found in an item (ADR 0031), and `segment_analysis`,
//! the episodes whose audio was compared.

use std::collections::HashMap;

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use foxden_core::SegmentKind;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::value_filters;

/// A stored segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredSegment {
    pub id: Uuid,
    pub item_id: ItemId,
    pub kind: SegmentKind,
    pub start_ticks: i64,
    pub end_ticks: i64,
    pub provider_id: String,
}

/// An episode file that can be compared with the rest of its season.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeFile {
    pub id: ItemId,
    pub season_id: ItemId,
    pub library_id: Option<ItemId>,
    pub path: String,
    pub run_time_ticks: Option<i64>,
    pub date_modified: DateTime<Utc>,
}

/// Reads and writes segments.
#[derive(Debug, Clone, Copy)]
pub struct MediaSegmentRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> MediaSegmentRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The segments of `item`, by start.
    ///
    /// # Errors
    /// The query fails.
    pub async fn of_item(&self, item: ItemId) -> Result<Vec<StoredSegment>, Error> {
        let rows = sqlx::query!(
            "SELECT id, segment_type, start_ticks, end_ticks, segment_provider_id
             FROM media_segments WHERE item_id = $1 ORDER BY start_ticks, segment_type",
            item.as_uuid(),
        )
        .fetch_all(self.pool)
        .await?;
        let mut segments = Vec::with_capacity(rows.len());
        for row in rows {
            let Some(kind) = SegmentKind::from_name(&row.segment_type) else {
                continue;
            };
            segments.push(StoredSegment {
                id: row.id,
                item_id: item,
                kind,
                start_ticks: row.start_ticks,
                end_ticks: row.end_ticks,
                provider_id: row.segment_provider_id,
            });
        }
        Ok(segments)
    }

    /// Makes `segments` the segments `provider` found in `item`; whether
    /// anything changed (identical rows are left alone).
    ///
    /// # Errors
    /// The query fails.
    pub async fn replace(
        &self,
        item: ItemId,
        provider: &str,
        segments: &[StoredSegment],
    ) -> Result<bool, Error> {
        let mut transaction = self.pool.begin().await?;
        let existing = sqlx::query!(
            "SELECT id, segment_type, start_ticks, end_ticks FROM media_segments
             WHERE item_id = $1 AND segment_provider_id = $2 ORDER BY id",
            item.as_uuid(),
            provider,
        )
        .fetch_all(&mut *transaction)
        .await?;
        let mut wanted: Vec<SegmentRow<'_>> = segments
            .iter()
            .map(|segment| SegmentRow {
                id: segment.id,
                kind: segment.kind.as_str(),
                start_ticks: segment.start_ticks,
                end_ticks: segment.end_ticks,
            })
            .collect();
        wanted.sort_unstable_by_key(|row| row.id);
        let current: Vec<SegmentRow<'_>> = existing
            .iter()
            .map(|row| SegmentRow {
                id: row.id,
                kind: row.segment_type.as_str(),
                start_ticks: row.start_ticks,
                end_ticks: row.end_ticks,
            })
            .collect();
        if wanted == current {
            return Ok(false);
        }
        sqlx::query!(
            "DELETE FROM media_segments WHERE item_id = $1 AND segment_provider_id = $2",
            item.as_uuid(),
            provider,
        )
        .execute(&mut *transaction)
        .await?;
        insert(&mut transaction, item, provider, &wanted).await?;
        transaction.commit().await?;
        Ok(true)
    }

    /// Every episode with a file, by season and episode order (owned
    /// libraries' remote episodes left out).
    ///
    /// # Errors
    /// The query fails.
    pub async fn season_episodes(&self) -> Result<Vec<EpisodeFile>, Error> {
        let rows = sqlx::query!(
            r#"SELECT id, season_id AS "season_id!", top_parent_id, path AS "path!",
                      run_time_ticks, date_modified
               FROM items
               WHERE kind = 'Episode' AND NOT is_virtual AND NOT is_folder
                 AND season_id IS NOT NULL AND path IS NOT NULL
                 AND owner_id IS NULL AND extra_type IS NULL
                 AND NOT EXISTS (SELECT 1 FROM libraries owned
                                 WHERE owned.id = items.top_parent_id
                                   AND owned.owner_id IS NOT NULL)
               ORDER BY season_id, parent_index_number NULLS LAST,
                        index_number NULLS LAST, sort_name, id"#,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| EpisodeFile {
                id: ItemId::from_uuid(row.id),
                season_id: ItemId::from_uuid(row.season_id),
                library_id: row.top_parent_id.map(ItemId::from_uuid),
                path: row.path,
                run_time_ticks: row.run_time_ticks,
                date_modified: row.date_modified,
            })
            .collect())
    }

    /// When each analysed episode was last changed, as it was analysed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn analysed(&self) -> Result<HashMap<ItemId, DateTime<Utc>>, Error> {
        let rows = sqlx::query!("SELECT item_id, date_modified FROM segment_analysis")
            .fetch_all(self.pool)
            .await?;
        Ok(rows
            .into_iter()
            .map(|row| (ItemId::from_uuid(row.item_id), row.date_modified))
            .collect())
    }

    /// Records `episodes` as analysed in their current state.
    ///
    /// # Errors
    /// The query fails.
    pub async fn mark_analysed(&self, episodes: &[EpisodeFile]) -> Result<(), Error> {
        let ids = value_filters::uuids(
            &episodes
                .iter()
                .map(|episode| episode.id)
                .collect::<Vec<ItemId>>(),
        );
        let dates: Vec<DateTime<Utc>> = episodes
            .iter()
            .map(|episode| episode.date_modified)
            .collect();
        sqlx::query!(
            "INSERT INTO segment_analysis (item_id, date_modified)
             SELECT * FROM UNNEST($1::uuid[], $2::timestamptz[])
             ON CONFLICT (item_id) DO UPDATE
             SET date_modified = EXCLUDED.date_modified, analysed_at = now()",
            &ids,
            &dates,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}

/// A segment row as compared and written.
#[derive(Debug, PartialEq, Eq)]
struct SegmentRow<'a> {
    id: Uuid,
    kind: &'a str,
    start_ticks: i64,
    end_ticks: i64,
}

/// Inserts `rows` for `item` and `provider`.
async fn insert(
    transaction: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    item: ItemId,
    provider: &str,
    rows: &[SegmentRow<'_>],
) -> Result<(), Error> {
    for row in rows {
        sqlx::query!(
            "INSERT INTO media_segments
             (id, item_id, segment_type, start_ticks, end_ticks, segment_provider_id)
             VALUES ($1, $2, $3, $4, $5, $6)",
            row.id,
            item.as_uuid(),
            row.kind,
            row.start_ticks,
            row.end_ticks,
            provider,
        )
        .execute(&mut **transaction)
        .await?;
    }
    Ok(())
}
