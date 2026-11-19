//! `Tagged`: a buffered oneOf object and its discriminator, for the
//! generated `Deserialize` impls of tagged oneOf enums.

use core::fmt;
use core::str::FromStr;

use serde::Deserialize;
use serde::Deserializer;
use serde::de::DeserializeOwned;
use serde::de::Error;
use serde_json::Value;

use crate::manual::lenient::Lenient;

/// A oneOf object read whole, with the value of its discriminator property.
pub struct Tagged {
    /// The discriminator value (e.g. `"KeepAlive"`).
    tag: String,
    /// The whole object, discriminator included.
    value: Value,
}

impl Tagged {
    /// Reads an object and its `property` (matched case-insensitively, as
    /// the server matches property names).
    ///
    /// # Errors
    /// Fails when the input is not an object or lacks a string `property`.
    pub fn read<'de, D: Deserializer<'de>>(
        deserializer: D,
        property: &'static str,
    ) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        let Some(object) = value.as_object() else {
            return Err(D::Error::custom(format!(
                "expected an object with a {property} discriminator"
            )));
        };
        let mut tag = None;
        for (key, entry) in object {
            if key.eq_ignore_ascii_case(property) {
                tag = entry.as_str();
                break;
            }
        }
        let Some(tag) = tag else {
            return Err(D::Error::missing_field(property));
        };
        Ok(Self {
            tag: tag.to_owned(),
            value,
        })
    }

    /// The discriminator parsed as its enum.
    ///
    /// # Errors
    /// Fails when the discriminator is not a value of `T`.
    pub fn kind<T, E>(&self) -> Result<T, E>
    where
        T: FromStr,
        T::Err: fmt::Display,
        E: Error,
    {
        self.tag.parse::<T>().map_err(E::custom)
    }

    /// The whole object as the variant struct, read leniently.
    ///
    /// # Errors
    /// Fails when the object does not deserialize as `T`.
    pub fn into_variant<T: DeserializeOwned, E: Error>(self) -> Result<T, E> {
        T::deserialize(Lenient::new(self.value)).map_err(E::custom)
    }

    /// The error for a discriminator this oneOf does not map.
    pub fn unexpected<E: Error>(&self, type_name: &str) -> E {
        E::custom(format!(
            "{type_name}: unexpected discriminator {:?}",
            self.tag
        ))
    }
}
