//! `ImportError`: why an import cannot go on.

use std::io;
use std::path::PathBuf;

use thiserror::Error;

/// Why an import cannot go on.
#[derive(Debug, Error)]
pub enum ImportError {
    /// A file or folder of the source cannot be read or copied.
    #[error("{path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    /// `jellyfin.db` cannot be read.
    #[error("jellyfin.db ({context}): {source}")]
    Database {
        context: String,
        #[source]
        source: rusqlite::Error,
    },
    /// The folder is not a Jellyfin installation this importer reads.
    #[error("{0}")]
    Unsupported(String),
    /// This server's database fails.
    #[error("the server's database: {0}")]
    Target(foxden_db::Error),
    /// An argument is malformed (such as a path mapping).
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
}

impl ImportError {
    /// An I/O error on `path`.
    #[must_use]
    pub fn io(path: impl Into<PathBuf>, source: io::Error) -> Self {
        Self::Io {
            path: path.into(),
            source,
        }
    }

    /// A failure of this server's database.
    #[must_use]
    pub fn target(error: foxden_db::Error) -> Self {
        Self::Target(error)
    }

    /// A database error while doing `context`.
    #[must_use]
    pub fn database(context: &str, source: rusqlite::Error) -> Self {
        Self::Database {
            context: context.to_owned(),
            source,
        }
    }
}
