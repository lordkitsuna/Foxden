//! Jellyfin's `ActivityLogs` as rows of `activity_log`, keeping their ids.

use jf_db::CopyRows;
use jf_db::CopyValue;

use crate::import_error::ImportError;
use crate::jellyfin_source::JellyfinSource;
use crate::source_values;

/// `Microsoft.Extensions.Logging.LogLevel` by stored integer.
const SEVERITIES: &[&str] = &[
    "Trace",
    "Debug",
    "Information",
    "Warning",
    "Error",
    "Critical",
    "None",
];

/// The activity log's rows.
///
/// # Errors
/// The query fails or a value is not as Jellyfin stores it.
pub(crate) fn read(source: &JellyfinSource) -> Result<CopyRows, ImportError> {
    struct Entry {
        id: i64,
        name: String,
        overview: Option<String>,
        short_overview: Option<String>,
        type_name: String,
        user_id: String,
        item_id: Option<String>,
        date_created: String,
        severity: i64,
    }
    let stored = source_values::rows(
        source.connection(),
        "reading the activity log",
        "SELECT * FROM ActivityLogs ORDER BY Id",
        |row| {
            Ok(Entry {
                id: row.get("Id")?,
                name: row.get("Name")?,
                overview: row.get("Overview")?,
                short_overview: row.get("ShortOverview")?,
                type_name: row.get("Type")?,
                user_id: row.get("UserId")?,
                item_id: row.get("ItemId")?,
                date_created: row.get("DateCreated")?,
                severity: row.get("LogSeverity")?,
            })
        },
    )?;
    let mut rows = CopyRows::new(
        "activity_log",
        &[
            "id",
            "name",
            "overview",
            "short_overview",
            "type",
            "user_id",
            "item_id",
            "date_created",
            "severity",
        ],
    );
    for entry in &stored {
        let severity = source_values::enum_name("LogLevel", SEVERITIES, entry.severity)?;
        rows.push(&[
            CopyValue::Integer(entry.id),
            CopyValue::Text(&entry.name),
            CopyValue::text(entry.overview.as_deref()),
            CopyValue::text(entry.short_overview.as_deref()),
            CopyValue::Text(&entry.type_name),
            CopyValue::Uuid(source_values::guid(&entry.user_id)?),
            CopyValue::text(entry.item_id.as_deref()),
            CopyValue::Timestamp(source_values::time(&entry.date_created)?),
            CopyValue::Text(severity),
        ]);
    }
    Ok(rows)
}
