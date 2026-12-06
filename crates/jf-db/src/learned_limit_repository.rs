//! `LearnedLimitRepository`: the `learned_device_limits` table (ADR 0019
//! safe retry), the bolder layers a device failed with, per media
//! characteristic.

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;

use crate::Error;

/// A layer a device cannot take for media like this.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LearnedLimit {
    pub device_id: String,
    pub layer: String,
    pub characteristic: String,
    pub play_session_id: String,
    pub learned_at: DateTime<Utc>,
}

/// Reads and writes what devices learned.
#[derive(Debug, Clone, Copy)]
pub struct LearnedLimitRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> LearnedLimitRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Records that `device_id` failed with each `(layer, characteristic)`
    /// in `play_session_id` (a repeat only renews the date and session).
    ///
    /// # Errors
    /// The query fails.
    pub async fn learn(
        &self,
        device_id: &str,
        limits: &[(String, String)],
        play_session_id: &str,
    ) -> Result<(), Error> {
        if limits.is_empty() {
            return Ok(());
        }
        let (layers, characteristics): (Vec<String>, Vec<String>) = limits.iter().cloned().unzip();
        sqlx::query!(
            "INSERT INTO learned_device_limits (device_id, layer, characteristic, play_session_id)
             SELECT $1, layer, characteristic, $4
             FROM unnest($2::text[], $3::text[]) AS limits(layer, characteristic)
             ON CONFLICT (device_id, layer, characteristic)
             DO UPDATE SET play_session_id = EXCLUDED.play_session_id, learned_at = now()",
            device_id,
            &layers,
            &characteristics,
            play_session_id,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// What `device_id` learned, or every device's limits without one,
    /// newest first.
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(&self, device_id: Option<&str>) -> Result<Vec<LearnedLimit>, Error> {
        let limits = sqlx::query_as!(
            LearnedLimit,
            "SELECT device_id, layer, characteristic, play_session_id, learned_at
             FROM learned_device_limits
             WHERE $1::text IS NULL OR device_id = $1
             ORDER BY learned_at DESC, device_id, layer, characteristic",
            device_id,
        )
        .fetch_all(self.pool)
        .await?;
        Ok(limits)
    }

    /// Forgets what `device_id` learned, all of it or only for `layer`
    /// (and `characteristic`); how many limits went.
    ///
    /// # Errors
    /// The query fails.
    pub async fn reset(
        &self,
        device_id: &str,
        layer: Option<&str>,
        characteristic: Option<&str>,
    ) -> Result<u64, Error> {
        let removed = sqlx::query!(
            "DELETE FROM learned_device_limits
             WHERE device_id = $1
               AND ($2::text IS NULL OR layer = $2)
               AND ($3::text IS NULL OR characteristic = $3)",
            device_id,
            layer,
            characteristic,
        )
        .execute(self.pool)
        .await?;
        Ok(removed.rows_affected())
    }
}
