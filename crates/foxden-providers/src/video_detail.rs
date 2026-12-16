//! `VideoDetail`: what `/x/streams/youtube/{id}` adds to a feed item.

use std::time::Duration;

use serde::Deserialize;

use crate::wire_values;

/// The detail of one YouTube video, fetched fresh when a user opens it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoDetail {
    /// HTML.
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub chapters: Vec<RemoteChapter>,
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub subtitles: Vec<RemoteSubtitle>,
}

/// A chapter marker.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoteChapter {
    pub title: String,
    /// A proxied thumbnail.
    #[serde(default)]
    pub image: Option<String>,
    /// Where it starts; `None` when rustpiped sends none.
    #[serde(default, deserialize_with = "wire_values::seconds_unless_negative")]
    pub start: Option<Duration>,
}

/// A WebVTT subtitle track, offered as an external track.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSubtitle {
    /// A proxied address serving WebVTT.
    pub url: String,
    #[serde(default)]
    pub mime_type: Option<String>,
    /// The track's name, for people.
    #[serde(default)]
    pub name: Option<String>,
    /// The language code.
    #[serde(default)]
    pub code: Option<String>,
    /// Made by YouTube's speech recognition.
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub auto_generated: bool,
}
