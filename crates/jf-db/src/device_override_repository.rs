//! `DeviceOverrideRepository`: the `device_overrides` table (ADR 0019),
//! an administrator's settings for a device over its profile, kept as the
//! API's JSON document.

use chrono::DateTime;
use chrono::Utc;
use serde_json::Value;
use sqlx::PgPool;

use crate::Error;

/// A device's stored settings.
#[derive(Debug, Clone, PartialEq)]
pub struct StoredOverride {
    pub device_id: String,
    pub settings: Value,
    pub updated_at: DateTime<Utc>,
}

/// Reads and writes device overrides.
#[derive(Debug, Clone, Copy)]
pub struct DeviceOverrideRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> DeviceOverrideRepository<'pool> {
    /// A repository using `pool`.
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// The settings for `device_id`, if any.
    ///
    /// # Errors
    /// The query fails.
    pub async fn get(&self, device_id: &str) -> Result<Option<StoredOverride>, Error> {
        let stored = sqlx::query_as!(
            StoredOverride,
            "SELECT device_id, settings, updated_at FROM device_overrides WHERE device_id = $1",
            device_id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(stored)
    }

    /// Every device's settings, by device id.
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(&self) -> Result<Vec<StoredOverride>, Error> {
        let stored = sqlx::query_as!(
            StoredOverride,
            "SELECT device_id, settings, updated_at FROM device_overrides ORDER BY device_id",
        )
        .fetch_all(self.pool)
        .await?;
        Ok(stored)
    }

    /// Replaces the settings for `device_id`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set(&self, device_id: &str, settings: &Value) -> Result<(), Error> {
        sqlx::query!(
            "INSERT INTO device_overrides (device_id, settings) VALUES ($1, $2)
             ON CONFLICT (device_id) DO UPDATE SET settings = EXCLUDED.settings, updated_at = now()",
            device_id,
            settings,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }

    /// Removes the settings for `device_id`; whether there were any.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete(&self, device_id: &str) -> Result<bool, Error> {
        let removed = sqlx::query!(
            "DELETE FROM device_overrides WHERE device_id = $1",
            device_id
        )
        .execute(self.pool)
        .await?;
        Ok(removed.rows_affected() > 0)
    }
}
