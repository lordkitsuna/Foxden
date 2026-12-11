//! `JfGuid`: GUIDs on the wire, 32 lowercase hex with no dashes.
//!
//! Jellyfin writes GUIDs in the .NET "N" format (`ToString("N")`) and reads
//! anything `Guid.Parse` accepts: N, hyphenated D, braced `{D}` (B) and
//! parenthesized `(D)` (P), case-insensitively. JSON `null` decodes to the
//! all-zero GUID on non-`Option` fields (matching the server's
//! `JsonGuidConverter`); `null` on `Option<JfGuid>` is `None` as usual.

use core::fmt;
use core::str::FromStr;

use serde::Deserialize;
use serde::Deserializer;
use serde::Serialize;
use serde::Serializer;
use serde::de::Error as _;

use uuid::Uuid;

use crate::Error;

/// A GUID as sent by Jellyfin: 32 lowercase hex, no dashes.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[must_use]
pub struct JfGuid(Uuid);

impl JfGuid {
    /// The all-zero GUID.
    pub const NIL: Self = Self(Uuid::nil());

    /// Wraps a `Uuid`.
    pub const fn from_uuid(value: Uuid) -> Self {
        Self(value)
    }

    /// The wrapped `Uuid`.
    #[must_use]
    pub const fn into_uuid(self) -> Uuid {
        self.0
    }

    /// True for the all-zero GUID.
    #[must_use]
    pub const fn is_nil(self) -> bool {
        self.0.is_nil()
    }
}

impl From<Uuid> for JfGuid {
    fn from(value: Uuid) -> Self {
        Self::from_uuid(value)
    }
}

impl fmt::Display for JfGuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0.simple())
    }
}

impl FromStr for JfGuid {
    type Err = Error;

    /// Parses a GUID in any accepted format (N, D, B `{D}`, P `(D)`,
    /// case-insensitive); the empty string is an error.
    fn from_str(value: &str) -> Result<Self, Self::Err> {
        // The uuid crate's `parse_str` already accepts N, D and B; only the
        // parenthesized P format needs handling first.
        let inner = value
            .strip_prefix('(')
            .and_then(|rest| rest.strip_suffix(')'))
            .unwrap_or(value);
        Uuid::parse_str(inner)
            .map(Self)
            .map_err(|source| Error::GuidParse {
                value: value.to_owned(),
                source,
            })
    }
}

impl Serialize for JfGuid {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for JfGuid {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value: Option<String> = Option::deserialize(deserializer)?;
        match value {
            Some(text) => text.parse::<Self>().map_err(D::Error::custom),
            None => Ok(Self::NIL),
        }
    }
}

impl schemars::JsonSchema for JfGuid {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Guid".into()
    }

    fn inline_schema() -> bool {
        true
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        schemars::json_schema!({"type": "string", "format": "uuid"})
    }
}
