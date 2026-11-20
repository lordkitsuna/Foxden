//! `ProbeError`: why a native probe gave up.

use thiserror::Error;

/// Why a native probe gave up. `Unsupported` means "use the next backend"
/// (ffprobe), not "the file is broken".
#[derive(Debug, Error)]
pub enum ProbeError {
    #[error("reading the file: {0}")]
    Io(#[from] std::io::Error),
    /// A container this probe does not read (yet).
    #[error("unsupported container: {0}")]
    Unsupported(&'static str),
    /// The file is not a valid instance of its container.
    #[error("invalid {container} file: {reason}")]
    Invalid {
        container: &'static str,
        reason: String,
    },
}

impl ProbeError {
    /// An invalid-file error for `container`.
    #[must_use]
    pub fn invalid(container: &'static str, reason: impl Into<String>) -> Self {
        Self::Invalid {
            container,
            reason: reason.into(),
        }
    }
}
