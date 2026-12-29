//! `TrackedSeriesRepository`: the `tracked_series` table (ADR 0083), the
//! channels (series of a user's own libraries) each user chose to see in
//! the home screen's Next Up.

use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::value_filters;

/// Reads and writes the tracked series.
#[derive(Debug, Clone, Copy)]
pub struct TrackedSeriesRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> TrackedSeriesRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Tracks `series` for `user` (again: nothing changes).
    ///
    /// # Errors
    /// The query fails.
    pub async fn track(&self, user: Uuid, series: ItemId) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO tracked_series (user_id, item_id) VALUES ($1, $2)
             ON CONFLICT (user_id, item_id) DO NOTHING",
            user,
            series.as_uuid(),
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Stops tracking `series` for `user`; whether it was tracked.
    ///
    /// # Errors
    /// The query fails.
    pub async fn untrack(&self, user: Uuid, series: ItemId) -> Result<bool, Error> {
        let removed = sqlx::query!(
            "DELETE FROM tracked_series WHERE user_id = $1 AND item_id = $2",
            user,
            series.as_uuid(),
        )
        .execute(self.pool)
        .await?;
        Ok(removed.rows_affected() > 0)
    }

    /// Those of `series` that `user` tracks, in no order.
    ///
    /// # Errors
    /// The query fails.
    pub async fn tracked_of(&self, user: Uuid, series: &[ItemId]) -> Result<Vec<ItemId>, Error> {
        let ids = value_filters::uuids(series);
        let rows = sqlx::query_scalar!(
            "SELECT item_id FROM tracked_series WHERE user_id = $1 AND item_id = ANY($2)",
            user,
            &ids,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows.into_iter().map(ItemId::from_uuid).collect())
    }
}
