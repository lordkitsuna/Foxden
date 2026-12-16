//! `HiddenResumeRepository`: the `hidden_resume_items` table (ADR 0026),
//! the series and videos each user dropped from Continue Watching and
//! Next Up.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::ItemId;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::value_filters;

/// An item a user hid.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HiddenItem {
    pub item_id: ItemId,
    pub hidden_at: DateTime<Utc>,
}

/// Reads and writes the hidden items.
#[derive(Debug, Clone, Copy)]
pub struct HiddenResumeRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> HiddenResumeRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Hides `item` for `user` (again: the date moves on).
    ///
    /// # Errors
    /// The query fails.
    pub async fn hide(&self, user: Uuid, item: ItemId) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO hidden_resume_items (user_id, item_id) VALUES ($1, $2)
             ON CONFLICT (user_id, item_id) DO UPDATE SET hidden_at = now()",
            user,
            item.as_uuid(),
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Shows `items` to `user` again; whether any was hidden.
    ///
    /// # Errors
    /// The query fails.
    pub async fn unhide(&self, user: Uuid, items: &[ItemId]) -> Result<bool, Error> {
        let ids = value_filters::uuids(items);
        let removed = sqlx::query!(
            "DELETE FROM hidden_resume_items WHERE user_id = $1 AND item_id = ANY($2)",
            user,
            &ids,
        )
        .execute(self.pool)
        .await?;
        Ok(removed.rows_affected() > 0)
    }

    /// The items `user` hid, latest first.
    ///
    /// # Errors
    /// The query fails.
    pub async fn hidden(&self, user: Uuid) -> Result<Vec<HiddenItem>, Error> {
        let rows = sqlx::query!(
            "SELECT item_id, hidden_at FROM hidden_resume_items WHERE user_id = $1
             ORDER BY hidden_at DESC, item_id",
            user,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|row| HiddenItem {
                item_id: ItemId::from_uuid(row.item_id),
                hidden_at: row.hidden_at,
            })
            .collect())
    }
}
