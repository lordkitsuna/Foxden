//! `DeviceRepository`: logged-in client sessions (Jellyfin's `Device`), each
//! with its access token.

use chrono::DateTime;
use chrono::Utc;
use foxden_core::UserAccess;
use sqlx::PgPool;
use uuid::Uuid;

use crate::Error;
use crate::token_hash;
use crate::user_access_row::UserAccessRow;

/// A stored device session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRecord {
    pub id: i64,
    pub user_id: Uuid,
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

/// One row of `queries/device_session.sql`.
struct DeviceSessionRow {
    id: i64,
    user_id: Uuid,
    app_name: String,
    app_version: String,
    device_name: String,
    device_id: String,
    is_active: bool,
    date_created: DateTime<Utc>,
    date_last_activity: DateTime<Utc>,
    username: String,
    permissions: Vec<String>,
    schedule_days: Vec<String>,
    schedule_starts: Vec<f64>,
    schedule_ends: Vec<f64>,
}

impl TryFrom<DeviceSessionRow> for (DeviceRecord, UserAccess) {
    type Error = Error;

    fn try_from(row: DeviceSessionRow) -> Result<Self, Error> {
        let user = UserAccess::try_from(UserAccessRow {
            id: row.user_id,
            username: row.username,
            permissions: row.permissions,
            schedule_days: row.schedule_days,
            schedule_starts: row.schedule_starts,
            schedule_ends: row.schedule_ends,
        })?;
        let device = DeviceRecord {
            id: row.id,
            user_id: row.user_id,
            app_name: row.app_name,
            app_version: row.app_version,
            device_name: row.device_name,
            device_id: row.device_id,
            is_active: row.is_active,
            date_created: row.date_created,
            date_last_activity: row.date_last_activity,
        };
        Ok((device, user))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DeviceRepository<'pool> {
    pub(crate) pool: &'pool PgPool,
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
            "INSERT INTO devices (user_id, token_hash, app_name, app_version, device_name, device_id)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING id, user_id, app_name, app_version, device_name, device_id,
                       is_active, date_created, date_last_activity",
            device.user_id,
            token_hash::token_hash(device.access_token),
            device.app_name,
            device.app_version,
            device.device_name,
            device.device_id,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(record)
    }

    /// Deletes the user's sessions on this device (Jellyfin's logout of
    /// `DeviceQuery { UserId, DeviceId }`, device ids compared exactly).
    /// Returns how many there were.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete_for_user_device(
        &self,
        user_id: Uuid,
        device_id: &str,
    ) -> Result<u64, Error> {
        let result = sqlx::query!(
            "DELETE FROM devices WHERE user_id = $1 AND device_id = $2",
            user_id,
            device_id,
        )
        .execute(self.pool)
        .await?;
        Ok(result.rows_affected())
    }

    /// Deletes the user's devices except the one holding `keep` (by hash:
    /// exact; Jellyfin's `RevokeUserTokens` ignores case, but `keep` is the
    /// caller's own token, which matched exactly). Returns the deleted devices'
    /// ids, whose sessions end too.
    ///
    /// # Errors
    /// The query fails.
    pub async fn revoke_user_tokens(
        &self,
        user_id: Uuid,
        keep: Option<&str>,
    ) -> Result<Vec<String>, Error> {
        let device_ids = sqlx::query_scalar!(
            "DELETE FROM devices
             WHERE user_id = $1 AND ($2::bytea IS NULL OR token_hash <> $2)
             RETURNING device_id",
            user_id,
            keep.map(token_hash),
        )
        .fetch_all(self.pool)
        .await?;
        Ok(device_ids)
    }

    /// Deletes the device holding `token` (matched by its hash; Jellyfin's
    /// `Logout(accessToken)`). Returns its device id when there was one.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete_by_access_token(&self, token: &str) -> Result<Option<String>, Error> {
        let device_id = sqlx::query_scalar!(
            "DELETE FROM devices WHERE token_hash = $1 RETURNING device_id",
            token_hash::token_hash(token),
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(device_id)
    }

    /// The device's custom name (`DeviceOptions.CustomName`), if set.
    ///
    /// # Errors
    /// The query fails.
    pub async fn custom_name(&self, device_id: &str) -> Result<Option<String>, Error> {
        let name = sqlx::query_scalar!(
            "SELECT custom_name FROM device_options WHERE device_id = $1",
            device_id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(name.flatten())
    }

    /// The session holding `token`.
    ///
    /// # Errors
    /// The query fails.
    pub async fn by_access_token(&self, token: &str) -> Result<Option<DeviceRecord>, Error> {
        let record = sqlx::query_as!(
            DeviceRecord,
            "SELECT id, user_id, app_name, app_version, device_name, device_id,
                    is_active, date_created, date_last_activity
             FROM devices WHERE token_hash = $1",
            token_hash::token_hash(token),
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(record)
    }

    /// The session holding `token` with its user's access, in one query
    /// (the per-request authentication lookup).
    ///
    /// # Errors
    /// The query fails or a stored value is not valid.
    pub async fn session_by_access_token(
        &self,
        token: &str,
    ) -> Result<Option<(DeviceRecord, UserAccess)>, Error> {
        let row = sqlx::query_file_as!(
            DeviceSessionRow,
            "queries/device_session.sql",
            token_hash::token_hash(token)
        )
        .fetch_optional(self.pool)
        .await?;
        row.map(<(DeviceRecord, UserAccess)>::try_from).transpose()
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
