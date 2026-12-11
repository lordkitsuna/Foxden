//! `FeedPage`: one page of rustpiped's `/x/feed`, and where to start one.

use chrono::DateTime;
use chrono::Utc;
use serde::Deserialize;

use crate::RemoteItem;

/// The most items one feed page may hold.
pub const MAX_FEED_PAGE: u32 = 200;

/// rustpiped's opaque feed position: stored as is, sent back to go on.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct FeedCursor(String);

impl FeedCursor {
    /// A cursor stored earlier.
    #[must_use]
    pub const fn new(cursor: String) -> Self {
        Self(cursor)
    }

    /// The cursor as rustpiped sent it, to store or send back.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Where a feed page starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedStart {
    /// Items rustpiped discovered after this time (a first sync, or
    /// when a stored cursor is refused).
    Since(DateTime<Utc>),
    /// Right after the page that gave this cursor.
    After(FeedCursor),
}

/// Items in discovery order. The feed never repeats or skips an item
/// between pages.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedPage {
    /// Oldest discovery first.
    pub items: Vec<RemoteItem>,
    /// `None` when the page came back short: the feed is caught up, and
    /// the last cursor seen is where the next sync starts.
    pub next_cursor: Option<FeedCursor>,
}
