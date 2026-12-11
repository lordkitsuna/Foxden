//! `HistoryEntry`: one video of a user's rustpiped watch history
//! (`GET /x/history`), with its resume position.

use std::time::Duration;

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

use crate::RemoteService;
use crate::wire_values;

/// A watched video and where the user stopped (YouTube only).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryEntry {
    /// The video's service; YouTube when absent.
    #[serde(default)]
    pub service: Option<RemoteService>,
    /// The video id.
    pub id: String,
    /// Where the user stopped.
    #[serde(default, deserialize_with = "wire_values::seconds_unless_negative")]
    pub position: Option<Duration>,
    /// The video's length, when known.
    #[serde(default, deserialize_with = "wire_values::seconds_unless_negative")]
    pub duration: Option<Duration>,
    /// When the position was recorded.
    #[serde(with = "chrono::serde::ts_milliseconds")]
    pub watched_at: DateTime<Utc>,
}

/// A page of the history, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryPage {
    #[serde(default, deserialize_with = "wire_values::null_as_default")]
    pub items: Vec<HistoryEntry>,
    /// The `before` of the next page (Unix ms); none at the end.
    #[serde(default)]
    pub next_before: Option<i64>,
}
