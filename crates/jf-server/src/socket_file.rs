//! `SocketFile`: removes a bound Unix socket's file when dropped.

use std::fs;
use std::path::Path;
use std::path::PathBuf;

/// The file of a bound Unix socket.
#[derive(Debug)]
pub struct SocketFile {
    path: PathBuf,
}

impl SocketFile {
    pub(crate) const fn new(path: PathBuf) -> Self {
        Self { path }
    }

    /// Where the socket is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for SocketFile {
    fn drop(&mut self) {
        if let Err(error) = fs::remove_file(&self.path) {
            tracing::warn!(path = %self.path.display(), %error, "cannot remove the socket file");
        }
    }
}
