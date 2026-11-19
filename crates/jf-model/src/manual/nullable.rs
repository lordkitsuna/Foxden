//! Field codecs for nullable value types, matching the server's converters.
//!
//! The generator attaches these with `#[serde(deserialize_with)]` /
//! `#[serde(serialize_with)]`; see docs/wire-format.md.

use serde::Deserialize;
use serde::Deserializer;
use serde::Serializer;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::JfGuid;
use crate::manual::lenient::Lenient;

/// Reads a nullable value type (`DateTime?`, `int?`, `bool?`, enum? ...):
/// `null` and the empty string are `None` (`JsonNullableStructConverter`).
///
/// # Errors
/// Fails when the value is neither empty nor a valid `T`.
pub fn empty_as_none<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    use serde::de::Error as _;

    let value = Value::deserialize(deserializer)?;
    match &value {
        Value::Null => Ok(None),
        Value::String(text) if text.is_empty() => Ok(None),
        _ => T::deserialize(Lenient::new(value))
            .map(Some)
            .map_err(D::Error::custom),
    }
}

/// Writes a `Guid?`: the all-zero GUID is written as `null`
/// (`JsonNullableGuidConverter`). `None` is skipped by the field's
/// `skip_serializing_if`.
///
/// Takes `&Option<_>` because that is what `serialize_with` passes.
///
/// # Errors
/// Only the serializer's own errors.
pub fn nil_guid_as_null<S: Serializer>(
    value: &Option<JfGuid>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(guid) if !guid.is_nil() => serializer.collect_str(guid),
        _ => serializer.serialize_none(),
    }
}
