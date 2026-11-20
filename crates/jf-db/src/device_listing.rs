//! Devices as `DeviceManager` lists them, with their user's name and the
//! device's options.

use chrono::DateTime;
use chrono::Utc;
use uuid::Uuid;

use crate::DeviceRepository;
use crate::Error;

/// A device session with its user's name and its device's custom name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceListing {
    pub user_id: Uuid,
    pub user_name: String,
    pub app_name: String,
    pub app_version: String,
    pub device_name: String,
    pub device_id: String,
    pub date_last_activity: DateTime<Utc>,
    pub custom_name: Option<String>,
}

/// A device's stored options (`DeviceOptions`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceOptionsRecord {
    pub id: i32,
    pub device_id: String,
    pub custom_name: Option<String>,
}

impl DeviceRepository<'_> {
    /// Every device session, most recently active first, then by device id
    /// (`GetDevicesForUser`).
    ///
    /// # Errors
    /// The query fails.
    pub async fn list(&self) -> Result<Vec<DeviceListing>, Error> {
        let devices = sqlx::query_as!(
            DeviceListing,
            "SELECT d.user_id, u.username AS user_name, d.app_name, d.app_version, d.device_name,
                    d.device_id, d.date_last_activity, o.custom_name
             FROM devices d
             JOIN users u ON u.id = d.user_id
             LEFT JOIN device_options o ON o.device_id = d.device_id
             ORDER BY d.date_last_activity DESC, d.device_id COLLATE \"C\", d.id"
        )
        .fetch_all(self.pool)
        .await?;
        Ok(devices)
    }

    /// The most recently active session of a device (`GetDevice`, device id
    /// exact).
    ///
    /// # Errors
    /// The query fails.
    pub async fn newest(&self, device_id: &str) -> Result<Option<DeviceListing>, Error> {
        let device = sqlx::query_as!(
            DeviceListing,
            "SELECT d.user_id, u.username AS user_name, d.app_name, d.app_version, d.device_name,
                    d.device_id, d.date_last_activity, o.custom_name
             FROM devices d
             JOIN users u ON u.id = d.user_id
             LEFT JOIN device_options o ON o.device_id = d.device_id
             WHERE d.device_id = $1
             ORDER BY d.date_last_activity DESC, d.id
             LIMIT 1",
            device_id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(device)
    }

    /// Deletes every session of a device (device id exact). Returns how
    /// many there were.
    ///
    /// # Errors
    /// The query fails.
    pub async fn delete_device(&self, device_id: &str) -> Result<u64, Error> {
        let result = sqlx::query!("DELETE FROM devices WHERE device_id = $1", device_id)
            .execute(self.pool)
            .await?;
        Ok(result.rows_affected())
    }

    /// A device's stored options.
    ///
    /// # Errors
    /// The query fails.
    pub async fn options(&self, device_id: &str) -> Result<Option<DeviceOptionsRecord>, Error> {
        let options = sqlx::query_as!(
            DeviceOptionsRecord,
            "SELECT id, device_id, custom_name FROM device_options WHERE device_id = $1",
            device_id,
        )
        .fetch_optional(self.pool)
        .await?;
        Ok(options)
    }

    /// Stores a device's custom name (`UpdateDeviceOptions`), creating its
    /// options when needed.
    ///
    /// # Errors
    /// The query fails.
    pub async fn set_custom_name(
        &self,
        device_id: &str,
        custom_name: Option<&str>,
    ) -> Result<DeviceOptionsRecord, Error> {
        let options = sqlx::query_as!(
            DeviceOptionsRecord,
            "INSERT INTO device_options (device_id, custom_name) VALUES ($1, $2)
             ON CONFLICT (device_id) DO UPDATE SET custom_name = EXCLUDED.custom_name
             RETURNING id, device_id, custom_name",
            device_id,
            custom_name,
        )
        .fetch_one(self.pool)
        .await?;
        Ok(options)
    }
}
