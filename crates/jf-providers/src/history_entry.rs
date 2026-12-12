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
#[serde(try_from = "HistoryWire")]
pub struct HistoryEntry {
    /// The video's service; YouTube when absent.
    pub service: Option<RemoteService>,
    /// The video id.
    pub id: String,
    /// Where the user stopped.
    pub position: Option<Duration>,
    /// The video's length, when known.
    pub duration: Option<Duration>,
    /// When the position was recorded.
    pub watched_at: DateTime<Utc>,
}

/// An entry as sent: the video named by `id`, or by its address (`url`,
/// `/watch?v=<id>`, as rustpiped's OpenAPI document gives it).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HistoryWire {
    #[serde(default)]
    service: Option<RemoteService>,
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    url: Option<String>,
    #[serde(default, deserialize_with = "wire_values::seconds_unless_negative")]
    position: Option<Duration>,
    #[serde(default, deserialize_with = "wire_values::seconds_unless_negative")]
    duration: Option<Duration>,
    #[serde(with = "chrono::serde::ts_milliseconds")]
    watched_at: DateTime<Utc>,
}

impl TryFrom<HistoryWire> for HistoryEntry {
    type Error = String;

    fn try_from(wire: HistoryWire) -> Result<Self, String> {
        let id = wire
            .id
            .or_else(|| wire.url.as_deref().and_then(video_id_of_url))
            .ok_or("a history entry names no video")?;
        Ok(Self {
            service: wire.service,
            id,
            position: wire.position,
            duration: wire.duration,
            watched_at: wire.watched_at,
        })
    }
}

/// The video id in a watch address (`/watch?v=<id>&...`).
fn video_id_of_url(url: &str) -> Option<String> {
    let (_, query) = url.split_once('?')?;
    for pair in query.split('&') {
        if let Some(id) = pair.strip_prefix("v=")
            && !id.is_empty()
        {
            return Some(id.to_owned());
        }
    }
    None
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_names_its_video_by_id_or_address() {
        let page: HistoryPage = serde_json::from_str(
            r#"{"items": [
                {"url": "/watch?v=abc123&t=5", "position": 30, "watchedAt": 1765400000000},
                {"id": "def456", "position": 10, "watchedAt": 1765300000000}
            ], "nextBefore": null}"#,
        )
        .expect("a page");
        let ids: Vec<&str> = page.items.iter().map(|entry| entry.id.as_str()).collect();
        assert_eq!(ids, ["abc123", "def456"]);
        assert_eq!(page.items[0].position, Some(Duration::from_secs(30)));
    }
}
