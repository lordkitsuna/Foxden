//! `VideoId`: a YouTube video id, as rustpiped's detail and playlist
//! routes take it.

/// A YouTube video id (`RemoteItem::id` of a YouTube item).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VideoId(String);

impl VideoId {
    #[must_use]
    pub const fn new(id: String) -> Self {
        Self(id)
    }

    /// The id as rustpiped sent it.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }
}
