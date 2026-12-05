//! `string_enum!`: the macro behind every generated string enum.

/// Declare a string enum exactly as it appears in the OpenAPI spec.
///
/// For each declaration, generates:
/// - the enum itself (unit variants, `Debug Clone Copy PartialEq Eq Hash`);
/// - `ALL`, every variant in spec order;
/// - `as_str(self) -> &'static str` returning the exact spec value;
/// - `Display` writing the exact spec value;
/// - `FromStr` (case-insensitive, `eq_ignore_ascii_case`), failing with
///   `Error::UnknownVariant`;
/// - `Default` (the first declared variant; .NET `default(T)`);
/// - `Serialize` (the exact spec value) and `Deserialize` (unknown values
///   are `Error::UnknownVariant`); matching Jellyfin, which rejects unknown
///   enum values.
///
/// The form `Name (null_or_empty = Variant) { ... }` reads `null` and the
/// empty string as `Variant`, for enums the server marks with
/// `[DefaultValue]` (`JsonDefaultStringEnumConverter`).
#[macro_export]
macro_rules! string_enum {
    (
        $(#[$doc:meta])*
        $name:ident {
            $( $variant:ident = $value:literal, )+
        }
    ) => {
        $crate::string_enum!(@define $(#[$doc])* $name { $( $variant = $value, )+ });

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text = String::deserialize(deserializer)?;
                text.parse::<Self>().map_err(serde::de::Error::custom)
            }
        }
    };
    (
        $(#[$doc:meta])*
        $name:ident (null_or_empty = $default:ident) {
            $( $variant:ident = $value:literal, )+
        }
    ) => {
        $crate::string_enum!(@define $(#[$doc])* $name { $( $variant = $value, )+ });

        impl<'de> serde::Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let text: Option<String> = Option::deserialize(deserializer)?;
                match text.as_deref() {
                    None | Some("") => Ok(Self::$default),
                    Some(text) => text.parse::<Self>().map_err(serde::de::Error::custom),
                }
            }
        }
    };
    (
        @define
        $(#[$doc:meta])*
        $name:ident {
            $first:ident = $first_value:literal,
            $( $variant:ident = $value:literal, )*
        }
    ) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum $name {
            $first,
            $( $variant, )*
        }

        impl $name {
            /// Every variant, in spec order.
            pub const ALL: &'static [Self] = &[$name::$first, $( $name::$variant, )*];

            /// The exact value in the OpenAPI spec.
            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self {
                    $name::$first => $first_value,
                    $( $name::$variant => $value, )*
                }
            }
        }

        impl core::fmt::Display for $name {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl core::default::Default for $name {
            fn default() -> Self {
                Self::$first
            }
        }

        impl core::str::FromStr for $name {
            type Err = $crate::Error;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                if text.eq_ignore_ascii_case($first_value) { return Ok(Self::$first); }
                $( if text.eq_ignore_ascii_case($value) { return Ok(Self::$variant); } )*
                Err(Self::Err::UnknownVariant {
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
    };
}
