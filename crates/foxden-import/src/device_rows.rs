//! Jellyfin's `ApiKeys`, `Devices` (session tokens) and `DeviceOptions`
//! as rows of `api_keys`, `devices` and `device_options`. Session tokens
//! are stored hashed here (ADR 0021), so clients stay signed in.

use foxden_db::CopyRows;
use foxden_db::CopyValue;

use crate::import_error::ImportError;
use crate::jellyfin_source::JellyfinSource;
use crate::source_values;

/// The rows of the device tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeviceRows {
    pub api_keys: CopyRows,
    pub devices: CopyRows,
    pub device_options: CopyRows,
}

impl DeviceRows {
    /// Reads the keys, sessions and device options of `source`.
    ///
    /// # Errors
    /// A query fails or a value is not as Jellyfin stores it.
    pub(crate) fn read(source: &JellyfinSource) -> Result<Self, ImportError> {
        let mut rows = Self {
            api_keys: CopyRows::new(
                "api_keys",
                &["name", "access_token", "date_created", "date_last_activity"],
            ),
            devices: CopyRows::new(
                "devices",
                &[
                    "user_id",
                    "token_hash",
                    "app_name",
                    "app_version",
                    "device_name",
                    "device_id",
                    "is_active",
                    "date_created",
                    "date_modified",
                    "date_last_activity",
                ],
            ),
            device_options: CopyRows::new("device_options", &["device_id", "custom_name"]),
        };
        read_api_keys(source, &mut rows.api_keys)?;
        read_devices(source, &mut rows.devices)?;
        read_device_options(source, &mut rows.device_options)?;
        Ok(rows)
    }
}

fn read_api_keys(source: &JellyfinSource, rows: &mut CopyRows) -> Result<(), ImportError> {
    struct ApiKey {
        name: String,
        access_token: String,
        date_created: String,
        date_last_activity: String,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading API keys",
        "SELECT Name, AccessToken, DateCreated, DateLastActivity FROM ApiKeys ORDER BY Id",
        |row| {
            Ok(ApiKey {
                name: row.get("Name")?,
                access_token: row.get("AccessToken")?,
                date_created: row.get("DateCreated")?,
                date_last_activity: row.get("DateLastActivity")?,
            })
        },
    )?;
    for key in stored {
        rows.push(&[
            CopyValue::Text(&key.name),
            CopyValue::Text(&key.access_token),
            CopyValue::Timestamp(source_values::time(&key.date_created)?),
            CopyValue::Timestamp(source_values::time(&key.date_last_activity)?),
        ]);
    }
    Ok(())
}

fn read_devices(source: &JellyfinSource, rows: &mut CopyRows) -> Result<(), ImportError> {
    struct Device {
        user_id: String,
        access_token: String,
        app_name: String,
        app_version: String,
        device_name: String,
        device_id: String,
        is_active: bool,
        date_created: String,
        date_modified: String,
        date_last_activity: String,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading devices",
        "SELECT * FROM Devices ORDER BY Id",
        |row| {
            Ok(Device {
                user_id: row.get("UserId")?,
                access_token: row.get("AccessToken")?,
                app_name: row.get("AppName")?,
                app_version: row.get("AppVersion")?,
                device_name: row.get("DeviceName")?,
                device_id: row.get("DeviceId")?,
                is_active: row.get("IsActive")?,
                date_created: row.get("DateCreated")?,
                date_modified: row.get("DateModified")?,
                date_last_activity: row.get("DateLastActivity")?,
            })
        },
    )?;
    for device in stored {
        let hash = foxden_db::token_hash(&device.access_token);
        rows.push(&[
            CopyValue::Uuid(source_values::guid(&device.user_id)?),
            CopyValue::Bytes(&hash),
            CopyValue::Text(&device.app_name),
            CopyValue::Text(&device.app_version),
            CopyValue::Text(&device.device_name),
            CopyValue::Text(&device.device_id),
            CopyValue::Bool(device.is_active),
            CopyValue::Timestamp(source_values::time(&device.date_created)?),
            CopyValue::Timestamp(source_values::time(&device.date_modified)?),
            CopyValue::Timestamp(source_values::time(&device.date_last_activity)?),
        ]);
    }
    Ok(())
}

fn read_device_options(source: &JellyfinSource, rows: &mut CopyRows) -> Result<(), ImportError> {
    struct DeviceOptions {
        device_id: String,
        custom_name: Option<String>,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading device options",
        "SELECT DeviceId, CustomName FROM DeviceOptions ORDER BY Id",
        |row| {
            Ok(DeviceOptions {
                device_id: row.get("DeviceId")?,
                custom_name: row.get("CustomName")?,
            })
        },
    )?;
    for options in &stored {
        rows.push(&[
            CopyValue::Text(&options.device_id),
            CopyValue::text(options.custom_name.as_deref()),
        ]);
    }
    Ok(())
}
