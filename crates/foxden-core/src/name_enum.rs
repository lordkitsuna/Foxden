//! `name_enum!`: enums stored and compared by their variant names.

use thiserror::Error;

/// A text that names no variant of the enum.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("unknown {type_name} {value:?}")]
pub struct UnknownName {
    /// The enum.
    pub type_name: &'static str,
    /// The text that was given.
    pub value: String,
}

/// Declares an enum whose variants are written as their own names (the
/// Jellyfin API names, also used in database `text` columns): `ALL`,
/// `as_str`, `Display`, exact-match `FromStr` failing with
/// [`UnknownName`], and serde as the name.
macro_rules! name_enum {
    (
        $(#[$meta:meta])*
        pub enum $name:ident {
            $( $(#[$variant_meta:meta])* $variant:ident, )+
        }
    ) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub enum $name {
            $( $(#[$variant_meta])* $variant, )+
        }

        impl $name {
            /// Every variant, in declaration order.
            pub const ALL: &'static [Self] = &[$( Self::$variant, )+];

            /// The variant's name.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $( Self::$variant => stringify!($variant), )+
                }
            }
        }

        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl core::str::FromStr for $name {
            type Err = $crate::UnknownName;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                for variant in Self::ALL {
                    if variant.as_str() == text {
                        return Ok(*variant);
                    }
                }
                Err($crate::UnknownName {
                    type_name: stringify!($name),
                    value: text.to_owned(),
                })
            }
        }

        impl serde::Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = <std::borrow::Cow<'de, str> as serde::Deserialize>::deserialize(deserializer)?;
                text.parse().map_err(serde::de::Error::custom)
            }
        }
    };
}

pub(crate) use name_enum;
