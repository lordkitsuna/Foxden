//! `LyricsMissRepository`: the tracks of a library still without lyrics,
//! and the `lyrics_misses` table: when a lyrics provider last had none
//! for one (P22d2, ADR 0067).

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use sqlx::PgPool;

use crate::Error;

/// Reads and writes lyrics misses.
#[derive(Debug, Clone, Copy)]
pub struct LyricsMissRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> LyricsMissRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The tracks of `library` (not extras, not virtual) with no lyrics
    /// stream and no miss since `missed_before`, by id.
    ///
    /// # Errors
    /// The query fails.
    pub async fn tracks_to_look_up(
        &self,
        library: ItemId,
        missed_before: DateTime<Utc>,
    ) -> Result<Vec<ItemId>, Error> {
        let rows = sqlx::query_scalar!(
            "SELECT i.id FROM items i
             WHERE i.top_parent_id = $1 AND i.kind = 'Audio'
               AND NOT i.is_virtual AND i.extra_type IS NULL
               AND NOT EXISTS (SELECT 1 FROM media_streams m
                               WHERE m.item_id = i.id AND m.stream_type = 'Lyric')
               AND NOT EXISTS (SELECT 1 FROM lyrics_misses l
                               WHERE l.item_id = i.id AND l.missed_at >= $2)
             ORDER BY i.id",
            library.as_uuid(),
            missed_before,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(ItemId::from_uuid).collect())
    }

    /// Notes that no lyrics were found for `track` at `at`.
    ///
    /// # Errors
    /// The query fails (an unknown track breaks the foreign key).
    pub async fn record(&self, track: ItemId, at: DateTime<Utc>) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO lyrics_misses (item_id, missed_at) VALUES ($1, $2)
             ON CONFLICT (item_id) DO UPDATE SET missed_at = EXCLUDED.missed_at",
            track.as_uuid(),
            at,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}
