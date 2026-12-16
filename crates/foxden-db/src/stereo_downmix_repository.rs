//! `StereoDownmixRepository`: the `stereo_downmix_devices` table (ADR
//! 0011), the user's per-device choice to have audio mixed to stereo on
//! the server.

use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// Reads and writes the stereo downmix preference.
#[derive(Debug, Clone, Copy)]
pub struct StereoDownmixRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> StereoDownmixRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Whether `user_id` wants stereo from the server on `device_id`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn is_enabled(&self, user_id: Uuid, device_id: &str) -> Result<bool, Error> {
        let enabled = sqlx::query_scalar!(
            r#"SELECT EXISTS (SELECT 1 FROM stereo_downmix_devices
                              WHERE user_id = $1 AND device_id = $2) AS "enabled!""#,
            user_id,
            device_id,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(enabled)
    }

    /// Turns the preference on or off for `user_id` on `device_id`.
    ///
    /// # Errors
    /// The query fails (an unknown user breaks the foreign key).
    pub async fn set(&self, user_id: Uuid, device_id: &str, enabled: bool) -> Result<(), Error> {
        if enabled {
            sqlx::query!(
                "INSERT INTO stereo_downmix_devices (user_id, device_id) VALUES ($1, $2)
                 ON CONFLICT DO NOTHING",
                user_id,
                device_id,
            )
            .execute(self.pool)
            .await?;
        } else {
            sqlx::query!(
                "DELETE FROM stereo_downmix_devices WHERE user_id = $1 AND device_id = $2",
                user_id,
                device_id,
            )
            .execute(self.pool)
            .await?;
        }
        Ok(())
    }
}
