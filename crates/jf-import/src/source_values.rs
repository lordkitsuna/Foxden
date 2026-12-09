//! Reading values as Jellyfin's EF Core stores them in SQLite: GUIDs as
//! uppercase text, dates as UTC text `yyyy-MM-dd HH:mm:ss.FFFFFFF`, enums
//! as integers.

use std::collections::HashSet;

use chrono::DateTime;
use chrono::NaiveDateTime;
use chrono::Utc;
use rusqlite::Connection;
use rusqlite::Row;
use uuid::Uuid;

use crate::import_error::ImportError;

/// Runs `sql` and reads each row with `read`.
///
/// # Errors
/// The query fails or a column has another type.
pub(crate) fn rows<T>(
    connection: &Connection,
    context: &'static str,
    sql: &str,
    mut read: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, ImportError> {
    let mut statement = connection
        .prepare(sql)
        .map_err(|error| ImportError::database(context, error))?;
    let mapped = statement
        .query_map([], |row| read(row))
        .map_err(|error| ImportError::database(context, error))?;
    let mut values = Vec::new();
    for value in mapped {
        values.push(value.map_err(|error| ImportError::database(context, error))?);
    }
    Ok(values)
}

/// The ids of the installation's users.
///
/// # Errors
/// The query fails or an id is not a GUID.
pub(crate) fn user_ids(connection: &Connection) -> Result<HashSet<Uuid>, ImportError> {
    let stored = rows(
        connection,
        "reading user ids",
        "SELECT Id FROM Users",
        |row| row.get::<_, String>("Id"),
    )?;
    let mut ids = HashSet::with_capacity(stored.len());
    for id in &stored {
        ids.insert(guid(id)?);
    }
    Ok(ids)
}

/// A stored GUID.
///
/// # Errors
/// The text is not a GUID.
pub(crate) fn guid(text: &str) -> Result<Uuid, ImportError> {
    Uuid::parse_str(text)
        .map_err(|error| ImportError::Unsupported(format!("{text:?} is not a GUID: {error}")))
}

/// A stored date (UTC, fractional seconds optional).
///
/// # Errors
/// The text is not such a date.
pub(crate) fn time(text: &str) -> Result<DateTime<Utc>, ImportError> {
    let parsed = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f")
        .or_else(|_| NaiveDateTime::parse_from_str(text, "%Y-%m-%dT%H:%M:%S%.f"))
        .map_err(|error| ImportError::Unsupported(format!("{text:?} is not a date: {error}")))?;
    Ok(parsed.and_utc())
}

/// A stored date that may be missing.
///
/// # Errors
/// The text is not a date.
pub(crate) fn optional_time(text: Option<&str>) -> Result<Option<DateTime<Utc>>, ImportError> {
    text.map(time).transpose()
}

/// The name of enum value `value` of `enum_name`, whose names are listed
/// in order of their integers from 0.
///
/// # Errors
/// The value has no name.
pub(crate) fn enum_name(
    enum_name: &str,
    names: &'static [&'static str],
    value: i64,
) -> Result<&'static str, ImportError> {
    usize::try_from(value)
        .ok()
        .and_then(|index| names.get(index))
        .copied()
        .ok_or_else(|| ImportError::Unsupported(format!("{enum_name} {value} is not known")))
}

/// A stored integer in an `i32` field (out of range: none).
pub(crate) fn narrow(value: Option<i64>) -> Option<i32> {
    value.and_then(|value| i32::try_from(value).ok())
}

/// A stored float in an `f32` field.
#[expect(clippy::cast_possible_truncation, reason = "a real column holds less")]
pub(crate) fn narrow_float(value: Option<f64>) -> Option<f32> {
    value.map(|value| value as f32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_with_and_without_fractions() {
        let with = time("2026-12-09 21:39:57.4071164").expect("parses");
        assert_eq!(with.to_rfc3339(), "2026-12-09T21:39:57.407116400+00:00");
        let without = time("0001-01-01 00:00:00").expect("parses");
        assert_eq!(without.to_rfc3339(), "0001-01-01T00:00:00+00:00");
    }

    #[test]
    fn enum_names_by_number() {
        assert_eq!(
            enum_name("SortOrder", &["Ascending", "Descending"], 1).ok(),
            Some("Descending")
        );
        assert!(enum_name("SortOrder", &["Ascending", "Descending"], 2).is_err());
    }
}
