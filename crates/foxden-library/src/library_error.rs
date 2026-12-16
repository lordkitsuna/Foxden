//! `LibraryError`: why a library service call failed.

use thiserror::Error;

/// A failed library service call, by the exception Jellyfin throws.
#[derive(Debug, Error)]
pub enum LibraryError {
    /// `ArgumentException`: a missing or invalid argument (400).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    /// `FileNotFoundException`/`DirectoryNotFoundException`: a library or
    /// a media folder that does not exist (404).
    #[error("not found: {0}")]
    NotFound(String),
    /// The database failed.
    #[error(transparent)]
    Database(#[from] foxden_db::Error),
}
