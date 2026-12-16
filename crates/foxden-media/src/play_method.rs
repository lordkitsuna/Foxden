//! `PlayMethod`: how a stream reaches the client.

/// Jellyfin's `PlayMethod`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum PlayMethod {
    /// The server encodes the stream.
    #[default]
    Transcode,
    /// The server copies the streams into another container.
    DirectStream,
    /// The client reads the file as it is.
    DirectPlay,
}

impl PlayMethod {
    /// Jellyfin's name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transcode => "Transcode",
            Self::DirectStream => "DirectStream",
            Self::DirectPlay => "DirectPlay",
        }
    }
}
