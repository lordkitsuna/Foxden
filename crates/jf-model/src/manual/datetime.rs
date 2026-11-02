//! `JfDateTime`: date-times on the wire as RFC 3339 with a `Z` suffix.
//!
//! Serialization matches `JsonDateTimeConverter`: the fractional part is
//! written in .NET ticks (100 ns) — 7 digits when the sub-second part is
//! below one millisecond, otherwise with trailing zeros trimmed; a `Z`
//! suffix is always written. Deserialization accepts RFC 3339 with any
//! number of fraction digits (0–9); a missing offset means UTC.

use core::fmt;
use core::str::FromStr;

use chrono::{DateTime, NaiveDateTime, Utc};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Error;

/// A date-time as sent by Jellyfin: RFC 3339, always `Z`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[must_use]
pub struct JfDateTime(DateTime<Utc>);

impl JfDateTime {
    /// Parses an RFC 3339 date-time; a missing offset means UTC.
    pub fn parse(value: &str) -> Result<Self, Error> {
        let dt = match DateTime::parse_from_rfc3339(value) {
            Ok(dt) => dt.with_timezone(&Utc),
            // .NET's `GetDateTime` also reads offset-less values; chrono's
            // `NaiveDateTime::from_str` accepts `T`-separated values with 0–9
            // fraction digits.
            Err(e) => NaiveDateTime::from_str(value)
                .map(|n| n.and_utc())
                .map_err(|_| Error::DateTimeParse {
                    value: value.to_owned(),
                    source: e,
                })?,
        };
        Ok(Self(dt))
    }

    /// The wrapped `chrono` value.
    pub const fn into_datetime(self) -> DateTime<Utc> {
        self.0
    }
}

impl From<DateTime<Utc>> for JfDateTime {
    fn from(value: DateTime<Utc>) -> Self {
        Self(value)
    }
}

impl fmt::Display for JfDateTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let dt = self.0;
        // 100-ns ticks of the sub-second part (0..=9_999_999).
        let ticks = dt.timestamp_subsec_nanos() / 100;
        let fraction = if ticks < 10_000 {
            format!("{ticks:07}")
        } else {
            let mut digits = format!("{ticks:07}");
            let end = digits.len() - digits.trim_end_matches('0').len();
            digits.truncate(digits.len() - end);
            digits
        };
        write!(f, "{}.{}Z", dt.format("%Y-%m-%dT%H:%M:%S"), fraction)
    }
}

impl FromStr for JfDateTime {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Default for JfDateTime {
    fn default() -> Self {
        // .NET `default(DateTime)`: 0001-01-01T00:00:00Z.
        Self(DateTime::<Utc>::MIN_UTC)
    }
}

impl Serialize for JfDateTime {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for JfDateTime {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        Self::parse(&s).map_err(D::Error::custom)
    }
}
