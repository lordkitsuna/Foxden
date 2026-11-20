//! Field codecs for list properties the server reads with
//! `JsonCommaDelimitedCollectionConverterFactory` or
//! `JsonPipeDelimitedCollectionConverterFactory`: a JSON array as usual,
//! or one string of delimited values, where values that do not convert are
//! skipped (`FormatException` ignored) and empty entries dropped.

use serde::Deserialize;
use serde::Deserializer;
use serde::de::DeserializeOwned;
use serde::de::Error as _;
use serde_json::Value;

use crate::manual::lenient::Lenient;

/// A comma-delimited list.
///
/// # Errors
/// The value is neither a string nor a list of `T`.
pub fn comma<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    read(deserializer, ',').map(Option::unwrap_or_default)
}

/// A nullable comma-delimited list.
///
/// # Errors
/// The value is neither null, a string nor a list of `T`.
pub fn comma_optional<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    read(deserializer, ',')
}

/// A nullable pipe-delimited list.
///
/// # Errors
/// The value is neither null, a string nor a list of `T`.
pub fn pipe_optional<'de, D, T>(deserializer: D) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    read(deserializer, '|')
}

fn read<'de, D, T>(deserializer: D, delimiter: char) -> Result<Option<Vec<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    let value = Value::deserialize(deserializer)?;
    match value {
        Value::Null => Ok(None),
        Value::String(text) => {
            let mut values = Vec::new();
            for entry in text.split(delimiter).filter(|entry| !entry.is_empty()) {
                let entry = Value::String(entry.trim().to_owned());
                if let Ok(parsed) = T::deserialize(Lenient::new(entry)) {
                    values.push(parsed);
                }
            }
            Ok(Some(values))
        }
        other => Vec::<T>::deserialize(Lenient::new(other))
            .map(Some)
            .map_err(D::Error::custom),
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use crate::generated::enums::MediaType;

    #[derive(Debug, Deserialize)]
    struct Body {
        #[serde(default, deserialize_with = "super::comma")]
        types: Vec<MediaType>,
    }

    fn types(json: &str) -> Vec<MediaType> {
        serde_json::from_str::<Body>(json).expect("body").types
    }

    #[test]
    fn arrays_and_delimited_strings() {
        assert_eq!(
            types(r#"{"types": ["Audio", "Video"]}"#),
            [MediaType::Audio, MediaType::Video]
        );
        assert_eq!(
            types(r#"{"types": "Audio, Nonsense,,Video"}"#),
            [MediaType::Audio, MediaType::Video],
            "unknown values are skipped"
        );
        assert!(types(r#"{"types": ""}"#).is_empty());
        assert!(types(r#"{"types": null}"#).is_empty());
        assert!(
            serde_json::from_str::<Body>(r#"{"types": ["Nonsense"]}"#).is_err(),
            "arrays stay strict"
        );
    }
}
