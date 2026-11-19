//! `DeviceRepository`: logged-in client sessions (Jellyfin's `Device`), each
//! with its access token.

use chrono::DateTime;
use chrono::Utc;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;

/// A stored device session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRecord {
    pub id: i64,
    pub user_id: Uuid,
    pub access_token: String,
    pub app_name: String,
    pub app_version: String,
    pub device_name: String,
    pub device_id: String,
    pub is_active: bool,
    pub date_created: DateTime<Utc>,
    pub date_last_activity: DateTime<Utc>,
}

/// A device session to create.
#[derive(Debug, Clone)]
pub struct NewDevice<'a> {
    pub user_id: Uuid,
    pub access_token: &'a str,
    pub app_name: &'a str,
    pub app_version: &'a str,
    pub device_name: &'a str,
    pub device_id: &'a str,
}

#[derive(Debug, Clone, Copy)]
pub struct DeviceRepository<'pool> {
    pool: &'pool PgPool,
}

impl<'pool> DeviceRepository<'pool> {
    #[must_use]
    pub const fn new(pool: &'pool PgPool) -> Self {
        Self { pool }
    }

    /// Stores a new session.
    ///
    /// # Errors
    /// The query fails (e.g. the token is already used or a value is too
    /// long for its column).
    pub async fn create(&self, device: &NewDevice<'_>) -> Result<DeviceRecord, Error> {
        let record = sqlx::query_as!(
            DeviceRecord,
            "INSERT INTO devices (user_id, access_token, app_name, app_version, device_name, device_id)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, user_id, access_token, app_name, app_version, device_name, device_id,
                       is_active, date_created, date_last_activity",
            device.user_id,
            device.access_token,
            device.app_name,
            device.app_version,
            device.device_name,
            device.device_id,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(record)
    }

    /// The session holding `token`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn by_access_token(&self, token: &str) -> Result<Option<DeviceRecord>, Error> {
        let record = sqlx::query_as!(
            DeviceRecord,
            "SELECT id, user_id, access_token, app_name, app_version, device_name, device_id,
                    is_active, date_created, date_last_activity
             FROM devices WHERE access_token = $1",
            token,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(record)
    }

    /// Saves what a request taught us about the session: its name, app
    /// version and last activity.
    ///
    /// # Errors
    /// The query fails.
    pub async fn update_seen(&self, device: &DeviceRecord) -> Result<(), Error> {
        sqlx::query!(
            "UPDATE devices SET device_name = $2, app_version = $3, date_last_activity = $4
             WHERE id = $1",
            device.id,
            device.device_name,
            device.app_version,
            device.date_last_activity,
        )
        .execute(self.pool)
        .await?;
        Ok(())
    }
}
