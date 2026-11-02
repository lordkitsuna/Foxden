//! `JfGuid`: GUIDs on the wire, 32 lowercase hex with no dashes.
//!
//! Jellyfin writes GUIDs in the .NET "N" format (`ToString("N")`) and reads
//! anything `Guid.Parse` accepts: N, hyphenated D, braced `{D}` (B) and
//! parenthesized `(D)` (P), case-insensitively. JSON `null` decodes to the
//! all-zero GUID on non-`Option` fields (matching the server's
//! `JsonGuidConverter`); `null` on `Option<JfGuid>` is `None` as usual.

use core::fmt;
use core::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::Error;

/// A GUID as sent by Jellyfin: 32 lowercase hex, no dashes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[must_use]
pub struct JfGuid(uuid::Uuid);

impl JfGuid {
    /// The all-zero GUID.
    pub const NIL: Self = Self(uuid::Uuid::nil());

    /// Parses a GUID in any accepted format (N, D, B `{D}`, P `(D)`,
    /// case-insensitive); the empty string is an error.
    pub fn parse(value: &str) -> Result<Self, Error> {
        // The uuid crate's `parse_str` already accepts N, D and B; only the
        // parenthesized P format needs handling first.
        let inner = value
            .strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(value);
        uuid::Uuid::parse_str(inner)
            .map(Self)
            .map_err(|source| Error::GuidParse {
                value: value.to_owned(),
                source,
            })
    }

    /// The wrapped `uuid::Uuid`.
    pub const fn into_uuid(self) -> uuid::Uuid {
        self.0
    }

    /// True for the all-zero GUID.
    pub const fn is_nil(self) -> bool {
        self.0.is_nil()
    }
}

impl From<uuid::Uuid> for JfGuid {
    fn from(value: uuid::Uuid) -> Self {
        Self(value)
    }
}

impl fmt::Display for JfGuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.simple())
    }
}

impl FromStr for JfGuid {
    type Err = Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl Serialize for JfGuid {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl Default for JfGuid {
    fn default() -> Self {
        Self::NIL
    }
}

impl<'de> Deserialize<'de> for JfGuid {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = Option::<String>::deserialize(deserializer)?;
        match s {
            Some(s) => Self::parse(&s).map_err(D::Error::custom),
            None => Ok(Self::NIL),
        }
    }
}
