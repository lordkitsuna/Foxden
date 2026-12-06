//! `SubtitleError`: why a subtitle could not be parsed or written.

use thiserror::Error;

/// A subtitle Jellyfin answers with an `ArgumentException` (400).
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SubtitleError {
    /// No loader reads files with this extension.
    #[error("Unsupported file extension: {0}")]
    UnsupportedExtension(String),
    /// The loaders found no paragraph.
    #[error("Unsupported format: {0}")]
    NoParagraphs(String),
    /// A loader threw while reading.
    #[error("Unreadable subtitle: {0}")]
    Unreadable(String),
    /// No writer for this output format.
    #[error("Unsupported format: {0}")]
    UnsupportedOutput(String),
}
