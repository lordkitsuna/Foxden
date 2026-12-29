//! Readers for rustpiped's field values: its guide promises `null` for
//! every field of a part not shipped yet, and Piped-style -1 for unknown
//! numbers, so no single odd value may fail a whole page.

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;
use serde::Deserializer;

/// The value, or its default when `null` (as well as when absent, with
/// `#[serde(default)]`).
pub fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// Seconds, where a negative number (-1: live, unknown) means none.
/// Fractions are kept.
pub fn seconds_unless_negative<'de, D>(deserializer: D) -> Result<Option<Duration>, D::Error>
where
    D: Deserializer<'de>,
{
    let seconds = Option::<f64>::deserialize(deserializer)?;
    Ok(seconds
        .filter(|seconds| seconds.is_finite() && *seconds >= 0.0)
        .map(Duration::from_secs_f64))
}

/// A count, where a negative number (-1) means unknown.
pub fn count_unless_negative<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let count = Option::<i64>::deserialize(deserializer)?;
    Ok(count.and_then(|count| u64::try_from(count).ok()))
}

/// A whole number, possibly sent as a float; negative (-1: unknown) or
/// not finite means none.
pub fn whole_unless_negative<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    let number = Option::<f64>::deserialize(deserializer)?;
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked finite and not negative; rounded"
    )]
    Ok(number
        .filter(|number| number.is_finite() && *number >= 0.0)
        .map(|number| number.round() as u64))
}

/// Unix milliseconds, where 0 or less (-1: unknown) means none.
pub fn time_unless_unset<'de, D>(deserializer: D) -> Result<Option<DateTime<Utc>>, D::Error>
where
    D: Deserializer<'de>,
{
    let milliseconds = Option::<i64>::deserialize(deserializer)?;
    Ok(milliseconds
        .filter(|milliseconds| *milliseconds > 0)
        .and_then(DateTime::from_timestamp_millis))
}
