//! `Lenient`: read JSON the way the server binds request bodies.
//!
//! ASP.NET Core's MVC options are `JsonSerializerDefaults.Web` plus
//! `JsonDefaults` (docs/wire-format.md, "Request bodies"), so the server:
//! - matches property names case-insensitively (last duplicate wins);
//! - reads numbers from JSON strings (`AllowReadingFromString`);
//! - reads any scalar token into a `string` property as its text
//!   (`JsonStringConverter`);
//! - stores `null` in reference-type properties. Rust has no null for a
//!   non-`Option` `Vec`, map, struct or `String`, so those read as empty /
//!   default instead.
//!
//! serde's derives match names exactly, so `Lenient` wraps a parsed
//! `serde_json::Value` and adapts each request: `deserialize_struct` maps
//! keys onto the `fields` serde passes in.

use std::vec;

use serde::Deserializer;
use serde::de::DeserializeOwned;
use serde::de::DeserializeSeed;
use serde::de::Error as _;
use serde::de::IntoDeserializer;
use serde::de::MapAccess;
use serde::de::SeqAccess;
use serde::de::Visitor;
use serde::forward_to_deserialize_any;
use serde_json::Error;
use serde_json::Map;
use serde_json::Number;
use serde_json::Value;

/// Parses `bytes` as JSON and reads it leniently as `T`.
///
/// The whole document becomes a `serde_json::Value` first, many times
/// the size of `bytes` (a `[0,0,...]` array over ten times): callers
/// bound the input, and parse long input off the async workers
/// (foxden-api's `JsonBody`).
///
/// # Errors
/// The bytes are not JSON, or the JSON does not fit `T` even leniently.
pub fn from_slice<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, Error> {
    let value: Value = serde_json::from_slice(bytes)?;
    T::deserialize(Lenient::new(value))
}

/// A `serde_json::Value` read with the server's request-body rules.
#[derive(Debug, Clone)]
pub struct Lenient {
    value: Value,
}

impl Lenient {
    /// Wraps a parsed value.
    #[must_use]
    pub const fn new(value: Value) -> Self {
        Self { value }
    }
}

impl<'de> Deserializer<'de> for Lenient {
    type Error = Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::Object(map) => visitor.visit_map(LenientMap::new(map, None)),
            Value::Array(items) => visitor.visit_seq(LenientSeq::new(items)),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::Null => visitor.visit_none(),
            value => visitor.visit_some(Self::new(value)),
        }
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        match self.value {
            Value::Object(map) => visitor.visit_map(LenientMap::new(map, Some(fields))),
            Value::Null => visitor.visit_map(LenientMap::new(Map::new(), Some(fields))),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::Object(map) => visitor.visit_map(LenientMap::new(map, None)),
            Value::Null => visitor.visit_map(LenientMap::new(Map::new(), None)),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_seq<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::Array(items) => visitor.visit_seq(LenientSeq::new(items)),
            Value::Null => visitor.visit_seq(LenientSeq::new(Vec::new())),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_str<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_string(visitor)
    }

    fn deserialize_string<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::String(text) => visitor.visit_string(text),
            Value::Number(number) => visitor.visit_string(number.to_string()),
            Value::Bool(flag) => visitor.visit_string(flag.to_string()),
            Value::Null => visitor.visit_string(String::new()),
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_i8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_i64(visitor)
    }

    fn deserialize_i16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_i64(visitor)
    }

    fn deserialize_i32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_i64(visitor)
    }

    fn deserialize_i64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::String(text) => match text.parse::<i64>() {
                Ok(number) => visitor.visit_i64(number),
                Err(_) => Err(Error::custom(format!("invalid integer string {text:?}"))),
            },
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_u8<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_u64(visitor)
    }

    fn deserialize_u16<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_u64(visitor)
    }

    fn deserialize_u32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_u64(visitor)
    }

    fn deserialize_u64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::String(text) => match text.parse::<u64>() {
                Ok(number) => visitor.visit_u64(number),
                Err(_) => Err(Error::custom(format!("invalid integer string {text:?}"))),
            },
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_f32<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        self.deserialize_f64(visitor)
    }

    fn deserialize_f64<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Error> {
        match self.value {
            Value::String(text) => match number_from_string(&text) {
                Some(number) => visitor.visit_f64(number),
                None => Err(Error::custom(format!("invalid number string {text:?}"))),
            },
            other => other.deserialize_any(visitor),
        }
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, Error> {
        visitor.visit_newtype_struct(self)
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        name: &'static str,
        variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Error> {
        self.value.deserialize_enum(name, variants, visitor)
    }

    forward_to_deserialize_any! {
        bool char bytes byte_buf unit unit_struct tuple tuple_struct identifier ignored_any
    }
}

/// A JSON number in a string, as `AllowReadingFromString` reads it: plain
/// JSON number syntax only (no `NaN`, `Infinity`, or surrounding spaces).
fn number_from_string(text: &str) -> Option<f64> {
    if text.trim() != text {
        return None;
    }
    let number: Number = serde_json::from_str(text).ok()?;
    number.as_f64()
}

/// One object member.
struct Entry {
    key: String,
    value: Value,
}

/// Object entries, keys mapped onto struct fields when `fields` is given.
struct LenientMap {
    entries: vec::IntoIter<Entry>,
    pending: Option<Value>,
}

impl LenientMap {
    fn new(map: Map<String, Value>, fields: Option<&'static [&'static str]>) -> Self {
        let mut entries: Vec<Entry> = Vec::with_capacity(map.len());
        for (key, value) in map {
            let Some(fields) = fields else {
                entries.push(Entry { key, value });
                continue;
            };
            let key = fields
                .iter()
                .find(|field| field.eq_ignore_ascii_case(&key))
                .map_or(key, |field| (*field).to_owned());
            // Case-insensitive duplicates: the last one wins, as on the server.
            match entries.iter_mut().find(|entry| entry.key == key) {
                Some(entry) => entry.value = value,
                None => entries.push(Entry { key, value }),
            }
        }
        Self {
            entries: entries.into_iter(),
            pending: None,
        }
    }
}

impl<'de> MapAccess<'de> for LenientMap {
    type Error = Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Error> {
        let Some(entry) = self.entries.next() else {
            return Ok(None);
        };
        self.pending = Some(entry.value);
        seed.deserialize(entry.key.into_deserializer()).map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, Error> {
        let value = self
            .pending
            .take()
            .ok_or_else(|| Error::custom("map value requested before its key"))?;
        seed.deserialize(Lenient::new(value))
    }
}

/// Array items, each read leniently.
struct LenientSeq {
    items: vec::IntoIter<Value>,
}

impl LenientSeq {
    fn new(items: Vec<Value>) -> Self {
        Self {
            items: items.into_iter(),
        }
    }
}

impl<'de> SeqAccess<'de> for LenientSeq {
    type Error = Error;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, Error> {
        match self.items.next() {
            Some(value) => seed.deserialize(Lenient::new(value)).map(Some),
            None => Ok(None),
        }
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}
