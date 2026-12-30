//! `Negotiation`: MVC output formatting as Jellyfin configures it
//! (`ApiServiceCollectionExtensions`: PascalCase and CamelCase JSON profile
//! formatters first, MVC's defaults, then CSS and XML;
//! `RespectBrowserAcceptHeader`, no 406), following ASP.NET Core 9's
//! `DefaultOutputFormatterSelector`.

use std::convert::Infallible;

use axum::extract::FromRequestParts;
use axum::http::HeaderMap;
use axum::http::HeaderValue;
use axum::http::StatusCode;
use axum::http::header;
use axum::http::request::Parts;
use axum::response::IntoResponse;
use axum::response::Response;
use serde::Serialize;

use crate::ApiError;

/// An output formatter, in Jellyfin's order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Formatter {
    /// `PascalCaseJsonProfileFormatter`.
    Pascal,
    /// `CamelCaseJsonProfileFormatter`.
    Camel,
    /// `StringOutputFormatter` (strings only).
    PlainText,
    /// MVC's `SystemTextJsonOutputFormatter` with Jellyfin's (Pascal) options.
    DefaultJson,
    /// `CssOutputFormatter` (strings only).
    Css,
    /// `XmlOutputFormatter`: writes `ToString()`. Only strings here; for
    /// other objects .NET writes the type's name, which is not ported.
    Xml,
}

const FORMATTERS: [Formatter; 6] = [
    Formatter::Pascal,
    Formatter::Camel,
    Formatter::PlainText,
    Formatter::DefaultJson,
    Formatter::Css,
    Formatter::Xml,
];

impl Formatter {
    fn media_types(self) -> &'static [&'static str] {
        match self {
            Self::Pascal => &[
                "application/json",
                "application/json; profile=\"PascalCase\"",
            ],
            Self::Camel => &["application/json; profile=\"CamelCase\""],
            Self::PlainText => &["text/plain"],
            Self::DefaultJson => &["application/json", "text/json"],
            Self::Css => &["text/css"],
            Self::Xml => &["text/xml"],
        }
    }

    const fn writes(self, is_string: bool) -> bool {
        match self {
            Self::Pascal | Self::Camel | Self::DefaultJson => true,
            Self::PlainText | Self::Css | Self::Xml => is_string,
        }
    }
}

/// One `Accept` entry.
#[derive(Debug, Clone, PartialEq)]
struct MediaRange {
    kind: String,
    subtype: String,
    /// Parameters before `q`, lowercased names, unquoted values.
    parameters: Vec<(String, String)>,
    quality: f64,
}

/// The request's `Accept` header, parsed once.
#[derive(Debug, Clone, Default)]
pub struct Negotiation {
    accept: Vec<MediaRange>,
}

impl Negotiation {
    /// From the request headers.
    #[must_use]
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let mut accept = Vec::new();
        for value in headers.get_all(header::ACCEPT) {
            let Ok(value) = value.to_str() else { continue };
            accept.extend(value.split(',').filter_map(parse_media_range));
        }
        // List.Sort is not stable, but equal qualities keep their order in
        // practice for these short lists; a stable sort gives that order.
        accept.sort_by(|left, right| right.quality.total_cmp(&left.quality));
        Self { accept }
    }

    /// The formatter and content type for a value (`is_string` for a
    /// `string` result): the first accepted range some formatter can write,
    /// else the first formatter that can write the value at all.
    fn select(&self, is_string: bool) -> (Formatter, &'static str) {
        for range in &self.accept {
            for formatter in FORMATTERS.into_iter().filter(|f| f.writes(is_string)) {
                if let Some(media) = formatter
                    .media_types()
                    .iter()
                    .find(|media| is_subset(media, range))
                {
                    return (formatter, media);
                }
            }
        }
        let formatter = FORMATTERS
            .into_iter()
            .find(|formatter| formatter.writes(is_string))
            .unwrap_or(Formatter::Pascal);
        (formatter, formatter.media_types()[0])
    }

    /// A 200 response with `value` serialized by the negotiated formatter.
    ///
    /// # Errors
    /// The value cannot be serialized.
    pub fn json<T: Serialize>(&self, value: &T) -> Result<Response, ApiError> {
        let (formatter, media) = self.select(false);
        let body = match formatter {
            Formatter::Camel => {
                let value = serde_json::to_value(value).map_err(serialize_error)?;
                serde_json::to_vec(&camel_case_keys(value))
            }
            _ => serde_json::to_vec(value),
        }
        .map_err(serialize_error)?;
        Ok(with_type(StatusCode::OK, media, body))
    }

    /// A 200 response for a `string` result: JSON string, or the text itself
    /// for `text/plain`, `text/css` and `text/xml` (nothing for "").
    ///
    /// # Errors
    /// Never in practice (a string always serializes).
    pub fn string(&self, value: &str) -> Result<Response, ApiError> {
        let (formatter, media) = self.select(true);
        let body = match formatter {
            Formatter::PlainText | Formatter::Css | Formatter::Xml => value.as_bytes().to_vec(),
            _ => serde_json::to_vec(value).map_err(serialize_error)?,
        };
        Ok(with_type(StatusCode::OK, media, body))
    }
}

/// A `string` result of an action with `[Produces("text/css")]`: whatever
/// the `Accept` header, only the CSS formatter can write it, so the text is
/// sent as `text/css; charset=utf-8` (empty body for "").
#[must_use]
pub fn css_response(text: &str) -> Response {
    with_type(StatusCode::OK, "text/css", text.as_bytes().to_vec())
}

impl<S: Send + Sync> FromRequestParts<S> for Negotiation {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Infallible> {
        Ok(Self::from_headers(&parts.headers))
    }
}

fn serialize_error(error: serde_json::Error) -> ApiError {
    ApiError::Internal(format!("serializing a response: {error}"))
}

/// A response with `media` plus `; charset=utf-8` (`TextOutputFormatter`).
fn with_type(status: StatusCode, media: &str, body: Vec<u8>) -> Response {
    let content_type = format!("{media}; charset=utf-8");
    let mut response = (status, body).into_response();
    if let Ok(value) = HeaderValue::from_str(&content_type) {
        response.headers_mut().insert(header::CONTENT_TYPE, value);
    }
    response
}

/// One comma-separated `Accept` element: `type/subtype` with parameters;
/// `q` (default 1) ends the media type's own parameters.
fn parse_media_range(text: &str) -> Option<MediaRange> {
    let mut pieces = text.split(';');
    let (kind, subtype) = pieces.next()?.trim().split_once('/')?;
    if kind.is_empty() || subtype.is_empty() {
        return None;
    }
    let mut parameters = Vec::new();
    let mut quality = 1.0;
    for piece in pieces {
        let Some((name, value)) = piece.split_once('=') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim().trim_matches('"').to_owned();
        if name == "q" {
            quality = value.parse().ok()?;
            break;
        }
        parameters.push((name, value));
    }
    Some(MediaRange {
        kind: kind.to_ascii_lowercase(),
        subtype: subtype.to_ascii_lowercase(),
        parameters,
        quality,
    })
}

/// `MediaType.IsSubsetOf`: `media` (a formatter's type) is within `range`.
fn is_subset(media: &str, range: &MediaRange) -> bool {
    let Some(media) = parse_media_range(media) else {
        return false;
    };
    let kind = range.kind == "*" || range.kind == media.kind;
    let subtype = range.subtype == "*" || range.subtype == media.subtype;
    let parameters = range.parameters.iter().all(|(name, value)| {
        media
            .parameters
            .iter()
            .any(|(own, own_value)| own == name && own_value.eq_ignore_ascii_case(value))
    });
    kind && subtype && parameters
}

/// Renames object keys with .NET's `JsonNamingPolicy.CamelCase`, as
/// Jellyfin's CamelCase options do: property names only. Dictionary keys
/// (`DictionaryKeyPolicy` is unset) keep their case, found by the name
/// of the property holding them (`DICTIONARIES`).
fn camel_case_keys(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut renamed = serde_json::Map::new();
            for (key, value) in map {
                let value = match dictionary_shape(&key) {
                    Some(shape) => keep_keys(value, shape),
                    None => camel_case_keys(value),
                };
                renamed.insert(camel_case(&key), value);
            }
            serde_json::Value::Object(renamed)
        }
        serde_json::Value::Array(items) => items.into_iter().map(camel_case_keys).collect(),
        other => other,
    }
}

/// How a dictionary property nests its keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DictionaryShape {
    /// Keys kept, values renamed as usual.
    Map,
    /// A map of maps (`Trickplay`: media source, then width).
    MapOfMaps,
    /// Named properties whose values are maps (`ImageBlurHashes`: image
    /// type, then tag).
    PropertiesOfMaps,
}

/// The spec's dictionary properties, by name (the 10.11.11 spec's
/// `additionalProperties` objects that HTTP answers carry; `Data`, a
/// map only in socket messages, is left out). A test checks the list
/// against the spec.
const DICTIONARIES: [(&str, DictionaryShape); 8] = [
    ("Arguments", DictionaryShape::Map),
    ("ArtistProviderIds", DictionaryShape::Map),
    ("CustomPrefs", DictionaryShape::Map),
    ("ImageBlurHashes", DictionaryShape::PropertiesOfMaps),
    ("ImageTags", DictionaryShape::Map),
    ("ProviderIds", DictionaryShape::Map),
    ("RequiredHttpHeaders", DictionaryShape::Map),
    ("Trickplay", DictionaryShape::MapOfMaps),
];

fn dictionary_shape(property: &str) -> Option<DictionaryShape> {
    DICTIONARIES
        .iter()
        .find(|(name, _)| *name == property)
        .map(|(_, shape)| *shape)
}

/// `value` (a dictionary of `shape`) with its keys kept and the rest
/// renamed; anything not an object is renamed as usual.
fn keep_keys(value: serde_json::Value, shape: DictionaryShape) -> serde_json::Value {
    let serde_json::Value::Object(map) = value else {
        return camel_case_keys(value);
    };
    let mut kept = serde_json::Map::new();
    for (key, value) in map {
        let (key, value) = match shape {
            DictionaryShape::Map => (key, camel_case_keys(value)),
            DictionaryShape::MapOfMaps => (key, keep_keys(value, DictionaryShape::Map)),
            DictionaryShape::PropertiesOfMaps => {
                (camel_case(&key), keep_keys(value, DictionaryShape::Map))
            }
        };
        kept.insert(key, value);
    }
    serde_json::Value::Object(kept)
}

/// `JsonCamelCaseNamingPolicy.FixCasing`: lowercase the leading run of
/// capitals, keeping the last one when a lowercase letter follows.
#[must_use]
pub fn camel_case(name: &str) -> String {
    let mut chars: Vec<char> = name.chars().collect();
    if chars.first().is_none_or(|first| !first.is_uppercase()) {
        return name.to_owned();
    }
    for index in 0..chars.len() {
        if index == 1 && !chars[index].is_uppercase() {
            break;
        }
        let next = chars.get(index + 1).copied();
        if index > 0 && next.is_some_and(|next| !next.is_uppercase()) {
            if next == Some(' ') {
                chars[index] = chars[index].to_lowercase().next().unwrap_or(chars[index]);
            }
            break;
        }
        chars[index] = chars[index].to_lowercase().next().unwrap_or(chars[index]);
    }
    chars.into_iter().collect()
}

#[cfg(test)]
mod tests;
