//! `JfDateTime`: date-times on the wire as RFC 3339 with a `Z` suffix.
//!
//! Serialization matches `JsonDateTimeConverter`: the fractional part is
//! written in .NET ticks (100 ns) — 7 digits when the sub-second part is
//! below one millisecond, otherwise with trailing zeros trimmed; a `Z`
//! suffix is always written. Deserialization accepts what .NET's
//! `Utf8JsonReader.GetDateTime` reads: RFC 3339 with any number of
//! fraction digits (0–9), seconds left out, or a date alone (midnight); a
//! missing offset means UTC.

use core::fmt;
use core::str::FromStr;

use chrono::DateTime;
use chrono::NaiveDate;
use chrono::NaiveDateTime;
use chrono::NaiveTime;
use chrono::Utc;
use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;
use serde::de::Error as _;

use crate::Error;

/// .NET `default(DateTime)`: 0001-01-01T00:00:00Z.
const DOTNET_DEFAULT: NaiveDate = match NaiveDate::from_ymd_opt(1, 1, 1) {
    Some(date) => date,
    None => panic!("0001-01-01 is a valid date"),
};

/// A date-time as sent by Jellyfin: RFC 3339, always `Z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[must_use]
pub struct JfDateTime(DateTime<Utc>);

impl JfDateTime {
    /// Wraps a `chrono` UTC date-time.
    pub const fn from_datetime(value: DateTime<Utc>) -> Self {
        Self(value)
    }

    /// The wrapped `chrono` value.
    #[must_use]
    pub const fn into_datetime(self) -> DateTime<Utc> {
        self.0
    }
}

impl From<DateTime<Utc>> for JfDateTime {
    fn from(value: DateTime<Utc>) -> Self {
        Self::from_datetime(value)
    }
}

impl fmt::Display for JfDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let datetime = self.0;
        // 100-ns ticks of the sub-second part (0..=9_999_999).
        let ticks = datetime.timestamp_subsec_nanos() / 100;
        let fraction = if ticks < 10_000 {
            format!("{ticks:07}")
        } else {
            let mut digits = format!("{ticks:07}");
            let significant = digits.trim_end_matches('0').len();
            digits.truncate(significant);
            digits
        };
        write!(f, "{}.{fraction}Z", datetime.format("%Y-%m-%dT%H:%M:%S"))
    }
}

impl FromStr for JfDateTime {
    type Err = Error;

    /// Parses an RFC 3339 date-time, or one of the shorter forms .NET
    /// reads ([`shorter_form`]); a missing offset means UTC.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let datetime = match DateTime::parse_from_rfc3339(value) {
            Ok(datetime) => datetime.with_timezone(&Utc),
            Err(source) => shorter_form(value).ok_or_else(|| Error::DateTimeParse {
                value: value.to_owned(),
                source,
            })?,
        };
        Ok(Self(datetime))
    }
}

/// The forms of .NET's `GetDateTime` (the ISO 8601-1:2019 extended
/// profile) that are not RFC 3339: no offset (UTC), no seconds, or a date
/// alone (midnight UTC). jellyfin-web's metadata editor sends a date it
/// changed alone (`"PremiereDate": "2024-05-13"`).
fn shorter_form(value: &str) -> Option<DateTime<Utc>> {
    // `T`-separated, with 0–9 fraction digits.
    if let Ok(naive) = value.parse::<NaiveDateTime>() {
        return Some(naive.and_utc());
    }
    if let Ok(zoned) = DateTime::parse_from_str(value, "%Y-%m-%dT%H:%M%:z") {
        return Some(zoned.with_timezone(&Utc));
    }
    let minutes = value.strip_suffix(['Z', 'z']).unwrap_or(value);
    if let Ok(naive) = NaiveDateTime::parse_from_str(minutes, "%Y-%m-%dT%H:%M") {
        return Some(naive.and_utc());
    }
    let date = value.parse::<NaiveDate>().ok()?;
    Some(date.and_time(NaiveTime::MIN).and_utc())
}

impl Default for JfDateTime {
    /// .NET `default(DateTime)`: 0001-01-01T00:00:00Z.
    fn default() -> Self {
        Self(DOTNET_DEFAULT.and_time(NaiveTime::MIN).and_utc())
    }
}

impl Serialize for JfDateTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for JfDateTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse::<Self>().map_err(D::Error::custom)
    }
}

impl schemars::JsonSchema for JfDateTime {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "DateTime".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "format": "date-time"})
    }
}
